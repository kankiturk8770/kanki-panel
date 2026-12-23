//! Servers as nodes: the list, a new one, a change, its removal here and there, who uses it
use super::*;

pub fn node_info(n: &Node) -> Value {
    // 3.85.2: an info stored before it was cleaned on arrival is cleaned here too (`crate::nodecall::clean_info`)
    serde_json::from_str(&n.info)
        .map(|v| crate::nodecall::clean_info(v, 0))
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

pub(super) async fn nodes_list(State(app): St, h: HeaderMap) -> Response {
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
pub(super) fn private_nodes_ok(app: &App) -> bool {
    app.env
        .get("ALLOW_PRIVATE_NODES")
        .map(|v| v.trim() == "1")
        .unwrap_or(false)
}

pub(super) async fn nodes_add(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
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
    let info = match crate::nodecall::remote_info_res(&app, &addr, &token, insecure).await {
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

pub(super) async fn nodes_edit(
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
        if let Err(e) =
            crate::nodecall::probe_info(&app, &probe.key, &addr, &token, insecure != 0).await
        {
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

pub(super) async fn nodes_delete(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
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
pub(super) struct Leftover {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) address: String,
    pub(super) token: String,
    pub(super) insecure: bool,
    pub(super) at: i64,
}

/// Held around every read-change-write of `nodes_leftover` (a node deleted while the loop saves is not lost)
pub(super) static LEFTOVER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(super) fn leftovers(app: &App) -> Vec<Leftover> {
    serde_json::from_str(&app.db.get("nodes_leftover")).unwrap_or_default()
}

pub(super) fn save_leftovers(app: &App, v: &[Leftover]) {
    app.db.set(
        "nodes_leftover",
        &serde_json::to_string(v).unwrap_or_else(|_| "[]".into()),
    );
}

/// Asks the node to cut its users off, remove its VPN services, close their ports and
/// uninstall its agent (3.6.8+). True when the node confirmed it.
/// 3.77.1: quiet (a deleted server that is gone must not write an error into the log every time it is asked)
pub(super) async fn remove_remote(app: &Arc<App>, n: &Node) -> bool {
    let empty = SyncReq {
        kcore: Some(json!({})),
        ..Default::default()
    };
    if crate::nodecall::remote_call_quiet(app, n, "/agent/sync", Some(&json!(empty)))
        .await
        .is_err()
    {
        return false;
    }
    matches!(crate::nodecall::remote_call_quiet(app, n, "/agent/remove", None).await, Ok(v) if v["ok"].as_bool() == Some(true))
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
pub(super) fn leftover_expired(x: &Leftover, t: i64) -> bool {
    t - x.at > LEFTOVER_TTL
}

/// How long a deleted node that does not answer is asked again: 3.77.1 15 minutes (3.68 had 72 hours; a deleted server
/// has nothing to do with the panel any more, and one that is gone was asked and logged every 30 minutes for days)
pub(super) const LEFTOVER_TTL: i64 = 15 * 60;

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
pub(super) async fn leftover_round(app: &Arc<App>) {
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
pub(super) fn assign_everyone(app: &App, id: &str, add: bool) -> Result<(), String> {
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

pub(super) async fn nodes_action(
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
                Ok(crate::apply::local_info_async(&app).await)
            } else {
                crate::nodecall::remote_info_res(&app, &n.address, &n.token, n.insecure).await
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
                crate::nodecall::remote_post(&app, &n, "/agent/repair").await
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
            let r = crate::nodecall::remote_post(&app, &n, "/agent/update").await;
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
