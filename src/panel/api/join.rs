//! A server that joins by itself with its own one-time token
use super::*;

/// The join token of a registration, taken out of its server while the registration runs, so two registrations at
/// once cannot both use it. Dropped without `used` (the registration failed), it is put back unless a new token was
/// made meanwhile.
pub(super) struct JoinClaim {
    pub(super) app: Arc<App>,
    pub(super) server: Box<crate::agents::TServer>,
    pub(super) used: bool,
}

impl JoinClaim {
    pub(super) fn take(app: &Arc<App>, given: &str) -> Option<JoinClaim> {
        crate::servers::claim_join(app, given).map(|s| JoinClaim {
            app: app.clone(),
            server: Box::new(s),
            used: false,
        })
    }
}

impl Drop for JoinClaim {
    fn drop(&mut self) {
        if !self.used {
            crate::servers::give_join_back(&self.app, &self.server);
        }
    }
}

/// The pin, client and signing state a join's first contact made under its one-off key: they go on every way out
/// of the join (an error, or the installer hanging up while the panel waits, which drops the request), so no
/// stray pin is left behind. `take_probe_pin` has copied it to the node's keys by then on success.
pub(super) struct ProbePin {
    pub(super) app: Arc<App>,
    pub(super) key: String,
}

impl Drop for ProbePin {
    fn drop(&mut self) {
        self.app.forget_node_pins(&self.key, &self.key);
    }
}

/// Public: called by the installer on the new server once its agent runs. The one-time token is the only credential.
pub(super) async fn node_join_register(State(app): St, Json(b): Json<Value>) -> Response {
    let given = b["token"].as_str().unwrap_or("").trim().to_string();
    // the token of one server added in Servers (its VPN part), taken here before any wait, so two registrations at
    // once cannot both use it; it is given back if this one fails (the installer says "run the same command again")
    let Some(mut claim) = JoinClaim::take(&app, &given) else {
        return err(
            StatusCode::FORBIDDEN,
            "the join token is wrong, already used or expired",
        );
    };
    let server = claim.server.clone();
    let name = server.name.clone();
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
    let replacing = (server.replace && !server.node.is_empty())
        .then(|| app.db.node(&server.node))
        .flatten();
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
    if let Some(id) = existing.as_ref().filter(|_| replacing.is_none()) {
        let others = if server.node.is_empty() {
            id == "local" || crate::servers::node_owner(&app, id).is_some_and(|o| o != server.id)
        } else {
            &server.node != id
        };
        if others {
            return err(
                StatusCode::CONFLICT,
                "this address belongs to another server's node",
            );
        }
    }
    // asked under a one-off key: the pins of a known node stay until the new one answered with its token
    let probe = ProbePin {
        app: app.clone(),
        key: format!("join-{}", rand_token(10).to_lowercase()),
    };
    let info = match crate::nodecall::probe_info(&app, &probe.key, &addr, &token, insecure).await {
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
    let enabled = server.vpn as i64;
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
    crate::servers::joined(&app, &server.id, &id);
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
