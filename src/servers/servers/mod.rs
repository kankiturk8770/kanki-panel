//! Servers: one list, one kind of server.
//!
//! The panel runs on one server ("local"). Every other server is a node of the panel and is added
//! with ONE command, which installs everything a server can do: the VPN (WireGuard, AmneziaWG,
//! Hysteria2: the node agent) and the server agent (tunnels, Xray, Kanki DNS
//! chat). What a server actually runs is then switched on in the panel, nothing more is typed on it.
//!
//! Inside, a server is still two records that run as two services on the machine: a VPN node (the
//! panel calls it) and an agent server (it calls the panel). They are linked here (`TServer.node`)
//! and shown as one. A server made before this version (only one of the two) gets the missing part
//! with one button (`complete`): a node starts the agent next to itself, an agent runs the installer
//! for the VPN part by itself.
//!
//! The VPN ports of every server are different from those of every other server (WireGuard,
//! AmneziaWG and Hysteria2), so one tunnel entry (the Iran server) can carry the ports of
//! all servers at once. A new server gets free ports before it is installed; servers that clash are
//! moved with `fix-ports`; a port a tunnel of the kanki-tunnel controller carries is not moved.
use crate::agents::{self as tp, TServer};
use crate::api::err;
use crate::db::Node;
use crate::guard;
use crate::ports;
use crate::util::{now, rand_token};
use crate::App;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

mod command;
mod cores;
mod files;
mod links;
mod numbers;
#[cfg(test)]
mod tests;
mod whole;

pub use command::*;
pub use cores::*;
use files::*;
pub use links::*;
pub use numbers::*;
pub use whole::*;

type St = State<Arc<App>>;

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/servers", get(list).post(add))
        .route("/api/servers/fix-ports", post(fix_ports))
        .route("/api/servers/direct", get(direct_get).put(direct_put))
        .route("/api/servers/:id", delete(remove).put(edit))
        .route("/api/servers/:id/complete", post(complete))
        .route("/api/servers/:id/vpn", post(vpn_switch))
        .route("/api/servers/:id/drop-vpn", post(drop_vpn))
        .route("/api/servers/:id/upkeep", post(upkeep))
        .route("/api/servers/:id/core", post(core_switch))
        .route("/api/servers/:id/ports", post(set_ports))
        .route("/api/servers/:id/role", post(role_set))
        .route("/api/servers/:id/tiers", post(tiers_set))
        .route("/api/servers/:id/cores", post(cores_set))
        .route("/api/servers/:id/command", get(command_again))
        .route("/api/servers/:id/replace", post(replace_machine))
        .route("/api/servers/:id/update", post(update_one))
        // outside /api/: a new server fetches them with its one-time token (no admin session there)
        .route("/dl/install.sh", get(dl_script))
        .route("/dl/kanki-panel", get(dl_bin))
        .route("/dl/kanki-panel.sha256", get(dl_sum))
        .route("/dl/kanki-panel.minisig", get(dl_sig))
}

// ------------------------------------------------------------------ addresses

// ------------------------------------------------------------------ ports

// ------------------------------------------------------------------ links between the two parts

// ------------------------------------------------------------------ the list

// ------------------------------------------------------------------ add / complete / switch / remove

/// { name?, loc?, addr?, tunnel?, tunnel_core? }
async fn edit(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    // everything is checked first: a refused field leaves every other one as it was
    let known = match id.strip_prefix("node:") {
        Some(nid) => app.db.node(nid).is_some(),
        None => id == "local" || tp::servers(&app).iter().any(|s| s.id == id),
    };
    if !known {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    // { tunnel: { name } }: the name of this server's tunnel configs in the app
    let twin = match b
        .get("tunnel")
        .filter(|t| t.is_object())
        .map(crate::twin::check)
    {
        Some(Ok(o)) => Some(o),
        Some(Err(e)) => return err(StatusCode::BAD_REQUEST, &e),
        None => None,
    };
    let addr = b["addr"].as_str().map(|a| a.trim().to_string());
    if addr
        .as_deref()
        .is_some_and(|a| !a.is_empty() && !crate::twin::valid_host(a))
    {
        return err(StatusCode::BAD_REQUEST, BAD_ADDR);
    }
    let name = b["name"]
        .as_str()
        .map(|s| s.trim().chars().take(40).collect::<String>())
        .filter(|s| !s.is_empty());
    // { cdn }: its domain behind a CDN
    let main = addr.clone().unwrap_or_else(|| tp::main_of(&app, &id));
    let cdn = match b["cdn"]
        .as_str()
        .map(|c| tp::clean_cdn(c, &[&main]))
        .transpose()
    {
        Ok(c) => c,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    // the addresses before the change: tunnels dialed at them follow at the end
    let was = (tp::main_of(&app, &id), tp::cdn_of(&app, &id));
    if cdn.as_deref() == Some("") {
        if let Some(t) = crate::tunnelapi::dialed_at(&id, &was.1).first() {
            return err(
                StatusCode::CONFLICT,
                &format!(
                    "tunnel {} goes through this CDN address: switch it to the main address first",
                    t.name
                ),
            );
        }
    }
    if let Some(o) = twin {
        crate::twin::put_opt(&app, &id, o);
    }
    let rename = |nid: &str, n: &str| match app
        .db
        .exec("UPDATE nodes SET name=?1 WHERE id=?2", &[&n, &nid])
    {
        Ok(_) => None,
        Err(e) => Some(err(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("the name was not saved: {}", e),
        )),
    };
    if id == "local" {
        if let Some(r) = name.as_deref().and_then(|n| rename("local", n)) {
            return r;
        }
        if let Some(l) = b["loc"].as_str() {
            app.db.set("tun_local_loc", &clean_loc(l));
        }
        if let Some(a) = &addr {
            app.db.set("tun_local_addr", a);
        }
        if let Some(c) = &cdn {
            tp::set_cdn(&app, "local", c);
        }
        return addresses_moved(&app, &id, was).await;
    }
    if let Some(nid) = id.strip_prefix("node:") {
        if let Some(r) = name.as_deref().and_then(|n| rename(nid, n)) {
            return r;
        }
        return Json(json!({ "ok": true })).into_response();
    }
    let guard = tp::servers_edit();
    let mut list = tp::servers(&app);
    let Some(s) = list.iter_mut().find(|s| s.id == id) else {
        return err(StatusCode::NOT_FOUND, "unknown server");
    };
    if let Some(n) = name {
        s.name = n;
        if !s.node.is_empty() {
            if let Some(r) = rename(&s.node, &s.name) {
                return r;
            }
        }
    }
    if let Some(l) = b["loc"].as_str() {
        s.loc = clean_loc(l);
    }
    if let Some(v) = b["ssl"].as_bool() {
        s.no_ssl = !v;
    }
    if let Some(c) = cdn {
        s.cdn = c;
    }
    // the main address is one for everything: what other servers dial, what users connect to, what Xray's links say
    let moved = addr.filter(|a| *a != s.addr);
    let node = s.node.clone();
    if let Some(a) = &moved {
        s.addr = a.clone();
    }
    tp::save_servers(&app, &list);
    drop(guard);
    if let Some(a) = moved.filter(|a| !a.is_empty()) {
        if !node.is_empty() {
            if let Err(e) = app.db.exec(
                "UPDATE nodes SET endpoint=?1, endpoint_mode='custom' WHERE id=?2",
                &[&a, &node],
            ) {
                return err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("the address was not saved: {}", e),
                );
            }
        }
        crate::xray::panel::set_address(&app, &id, &a);
    }
    addresses_moved(&app, &id, was).await
}

// ------------------------------------------------------------------ downloads for a new server
