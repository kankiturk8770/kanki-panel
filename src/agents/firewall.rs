//! The firewall of every server in one place (4.0): the guard's switch and its confirmation, the open ports with what each
//! one is for, the ones nothing uses, and closing them. What runs on the server itself is `crate::fw`.
use super::{blocking, local_name, save_servers, seen, servers, servers_edit};
use crate::api::err;
use crate::guard;
use crate::util::now;
use crate::App;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

type St = State<Arc<App>>;

pub(super) fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/firewall", get(list))
        .route("/api/firewall/guard", post(guard_all))
        .route("/api/firewall/:id/guard", post(server_guard))
        .route("/api/firewall/:id/close", post(server_fw_close))
}

/// A server's report is this old at most to call it connected
const ONLINE_SECS: i64 = 60;

/// GET /api/firewall: every server's firewall as it reported it last. `want` = the switch, `on` = the guard runs there,
/// `active` = ufw is on, `ports` = [[rule, [what it is for]]], `unused` = open and used by nothing, `manual` = rules made
/// by hand on the server, `note` = why the switch went off again
async fn list(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    let local_fw = match tokio::task::spawn_blocking(crate::fw::report).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("firewall: this server's state could not be read: {}", e);
            Value::Null
        }
    };
    let sn = seen().lock().unwrap_or_else(|e| e.into_inner()).clone();
    let row = |id: &str, name: &str, fw: &Value, online: bool| {
        json!({
            "id": id, "name": name, "cc": crate::exitgeo::cc(&app, id), "online": online,
            "want": guard_wanted(&app, id), "note": app.db.get(&format!("fw_guard_note_{}", id)),
            "on": fw["guard"]["on"] == true, "confirmed": fw["guard"]["confirmed"] == true,
            "active": fw["active"] == true, "installed": fw["ufw"] == true,
            "ports": fw["ports"].as_array().cloned().unwrap_or_default(),
            "unused": fw["unused"].as_array().cloned().unwrap_or_default(),
            "manual": fw["manual"].as_array().cloned().unwrap_or_default(),
        })
    };
    let mut out = vec![row("local", &local_name(&app), &local_fw, true)];
    for s in servers(&app) {
        let x = sn.get(&s.id);
        out.push(row(
            &s.id,
            &s.name,
            x.map(|x| &x.fw).unwrap_or(&Value::Null),
            x.is_some_and(|x| now() - x.at <= ONLINE_SECS),
        ));
    }
    Json(json!({ "servers": out })).into_response()
}

/// At most this many ports and rules of one server are kept, and this much of a rule's text
const MAX_RULES: usize = 400;
const MAX_RULE_TEXT: usize = 200;

/// The firewall as a server reported it, with only what the panel knows: a port is a port. A server someone broke into
/// must not reach the admin's page through a text it made up
pub(super) fn clean(fw: &Value) -> Value {
    let text = |v: &Value| -> Option<String> {
        v.as_str().map(|s| s.chars().take(MAX_RULE_TEXT).collect())
    };
    let list = |k: &str| fw[k].as_array().into_iter().flatten().take(MAX_RULES);
    let ports: Vec<Value> = list("ports")
        .filter_map(|p| {
            let rule = p[0].as_str().filter(|r| crate::fw::valid_rule(r))?;
            let of = p[1].as_array().into_iter().flatten().take(MAX_RULES);
            Some(json!([rule, of.filter_map(text).collect::<Vec<_>>()]))
        })
        .collect();
    let unused: Vec<&str> = list("unused")
        .filter_map(|r| r.as_str().filter(|r| crate::fw::valid_rule(r)))
        .collect();
    json!({
        "active": fw["active"] == true,
        "ufw": fw["ufw"] == true,
        "guard": {
            "on": fw["guard"]["on"] == true,
            "confirmed": fw["guard"]["confirmed"] == true,
            "note": text(&fw["guard"]["note"]).unwrap_or_default(),
        },
        "ports": ports,
        "unused": unused,
        "manual": list("manual").filter_map(text).collect::<Vec<_>>(),
    })
}

/// What the panel saw just before it asked a server for the guard: the tunnels up then (they must stay
/// up) and when; the server's node must sync after that too
#[derive(Clone)]
pub(super) struct GuardWatch {
    /// when the panel first saw the guard on and not confirmed yet (the panel's clock; 0 = not yet)
    seen_on: i64,
    tunnels_up: Vec<String>,
}

pub(super) fn guard_watch() -> &'static Mutex<HashMap<String, GuardWatch>> {
    static G: OnceLock<Mutex<HashMap<String, GuardWatch>>> = OnceLock::new();
    G.get_or_init(Default::default)
}

/// servers that get `fw_fresh` once (a press of the switch: an earlier failure note is forgotten)
pub(super) fn guard_fresh() -> &'static Mutex<HashSet<String>> {
    static G: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    G.get_or_init(Default::default)
}

/// the panel waits this long after the guard went on before it judges (the node syncs every few seconds)
const GUARD_SETTLE: i64 = 25;
/// … and gives up this long after it (well before the server's own `fw::GUARD_CONFIRM_SECS`)
const GUARD_GIVE_UP: i64 = 120;

/// The ids of the controller's tunnels through server `sid` that are up now
fn tunnels_up_of(sid: &str) -> Vec<String> {
    crate::tunnelapi::snapshot()
        .routes
        .iter()
        .filter(|r| r.up && (r.entry == sid || r.exit == sid))
        .map(|r| r.id.clone())
        .collect()
}

/// whether the guard is asked for server `sid`
pub fn guard_wanted(app: &App, sid: &str) -> bool {
    if sid == "local" {
        return app.db.get("fw_guard_local") == "1";
    }
    servers(app).iter().any(|s| s.id == sid && s.fw_guard)
}

fn set_guard(app: &App, sid: &str, on: bool) {
    if sid == "local" {
        app.db.set("fw_guard_local", if on { "1" } else { "0" });
        return;
    }
    let _edit = servers_edit();
    let mut list = servers(app);
    if let Some(s) = list.iter_mut().find(|s| s.id == sid) {
        s.fw_guard = on;
    }
    save_servers(app, &list);
}

/// The panel's answer about the guard to server `sid` that reported `g` (`fw::Guard`): (asked for it,
/// confirm it works). It confirms once the server's node synced after the guard went on and every tunnel
/// that was up before is up again; it gives up (and turns the switch off) when that does not happen.
pub(super) fn guard_answer(app: &App, sid: &str, g: &Value) -> (bool, bool) {
    let want = guard_wanted(app, sid);
    if !want {
        guard_watch()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(sid);
        return (false, false);
    }
    let (on, confirmed) = (
        g["on"].as_bool() == Some(true),
        g["confirmed"].as_bool() == Some(true),
    );
    let note = g["note"].as_str().unwrap_or("");
    // the server could not, or rolled it back: the switch goes off and says why
    if !on && !note.is_empty() {
        set_guard(app, sid, false);
        app.db.set(&format!("fw_guard_note_{}", sid), note);
        guard_watch()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(sid);
        return (false, false);
    }
    if !on || confirmed {
        return (true, false);
    }
    let t = now();
    // times on the panel's own clock (the server's may differ)
    let watch = {
        let mut gw = guard_watch().lock().unwrap_or_else(|e| e.into_inner());
        // a panel restarted meanwhile knows no tunnels from before: only the VPN part is checked
        let w = gw.entry(sid.to_string()).or_insert(GuardWatch {
            seen_on: 0,
            tunnels_up: vec![],
        });
        if w.seen_on == 0 {
            w.seen_on = t;
        }
        w.clone()
    };
    let since = watch.seen_on;
    if t - since < GUARD_SETTLE {
        return (true, false);
    }
    // the VPN part of the machine: the panel reached it after the firewall went on
    let node_id = if sid == "local" {
        String::new()
    } else {
        servers(app)
            .into_iter()
            .find(|s| s.id == sid)
            .map(|s| s.node)
            .unwrap_or_default()
    };
    let node_ok = node_id.is_empty()
        || app
            .db
            .node(&node_id)
            .map(|n| !n.enabled || (n.online && n.last_sync >= since))
            .unwrap_or(true);
    let up = tunnels_up_of(sid);
    let tunnels_ok = watch.tunnels_up.iter().all(|id| up.contains(id));
    if node_ok && tunnels_ok {
        guard_watch()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(sid);
        return (true, true);
    }
    if t - since > GUARD_GIVE_UP {
        let why = if !node_ok {
            "the panel could not reach this server's VPN part with the firewall on"
        } else {
            "a tunnel of this server did not come back with the firewall on"
        };
        set_guard(app, sid, false);
        app.db.set(&format!("fw_guard_note_{}", sid), why);
        guard_watch()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(sid);
        // the switch is off: the server turns ufw off on this very answer
        return (false, false);
    }
    (true, false)
}

/// { on }: the guard of one server ("local" = the panel's own)
async fn server_guard(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    let on = b["on"].as_bool().unwrap_or(false);
    if id != "local" && !servers(&app).iter().any(|s| s.id == id) {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    guard_switch(&app, &id, on);
    Json(json!({ "ok": true })).into_response()
}

fn guard_switch(app: &App, id: &str, on: bool) {
    set_guard(app, id, on);
    app.db.set(&format!("fw_guard_note_{}", id), "");
    if on {
        guard_watch()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                id.to_string(),
                GuardWatch {
                    seen_on: 0,
                    tunnels_up: tunnels_up_of(id),
                },
            );
        guard_fresh()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_string());
    }
}

/// { on }: the guard of every server at once (the panel's own included)
async fn guard_all(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    let on = b["on"].as_bool().unwrap_or(false);
    let ids: Vec<String> = std::iter::once("local".to_string())
        .chain(servers(&app).into_iter().map(|s| s.id))
        .collect();
    for id in &ids {
        guard_switch(&app, id, on);
    }
    Json(json!({ "ok": true, "servers": ids.len() })).into_response()
}

/// Firewall rules the admin asked to close on a server (open in ufw, nothing uses them)
pub(super) fn fw_closes() -> &'static Mutex<HashMap<String, Vec<String>>> {
    static S: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// { rules: ["8443/tcp"] }: close firewall ports nothing uses (the server checks each one again)
async fn server_fw_close(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    let rules: Vec<String> = b["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str())
        .filter(|r| crate::fw::valid_rule(r))
        .map(|r| r.to_string())
        .collect();
    if rules.is_empty() {
        return err(StatusCode::BAD_REQUEST, "no port to close");
    }
    if id == "local" {
        blocking("firewall close", move || crate::fw::close_unused(&rules)).await;
        return Json(json!({ "ok": true })).into_response();
    }
    if !servers(&app).iter().any(|s| s.id == id) {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    fw_closes()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, rules);
    Json(json!({ "ok": true })).into_response()
}

#[cfg(test)]
mod guard_tests {
    use super::super::TServer;
    use super::*;

    /// The panel confirms only once the server's VPN part synced after the firewall went on; a server
    /// that stays unreachable gets the switch turned off (and the reason kept)
    #[test]
    fn the_panel_confirms_or_rolls_back() {
        let app = crate::test_app();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info,online,last_sync) VALUES('n1','DE','https://de:1','de','t','{}',1,0)", &[]).unwrap();
        save_servers(
            &app,
            &[TServer {
                id: "g1".into(),
                name: "DE".into(),
                node: "n1".into(),
                ..Default::default()
            }],
        );
        // not asked: nothing
        assert_eq!(guard_answer(&app, "g1", &json!({})), (false, false));
        guard_switch(&app, "g1", true);
        assert!(guard_wanted(&app, "g1"));
        // the server has not turned it on yet, then has: asked, not confirmed (too soon)
        assert_eq!(
            guard_answer(&app, "g1", &json!({ "on": false })),
            (true, false)
        );
        let on = json!({ "on": true, "confirmed": false, "since": 1 });
        assert_eq!(guard_answer(&app, "g1", &on), (true, false));
        // settled, but the node did not sync since: still waiting
        guard_watch().lock().unwrap().get_mut("g1").unwrap().seen_on = now() - GUARD_SETTLE - 1;
        assert_eq!(guard_answer(&app, "g1", &on), (true, false));
        // the panel reached the node afterwards: confirmed
        app.db
            .exec("UPDATE nodes SET last_sync=?1 WHERE id='n1'", &[&now()])
            .unwrap();
        assert_eq!(guard_answer(&app, "g1", &on), (true, true));
        // a second run: the node never answers again → given up, the switch off, the reason kept
        guard_switch(&app, "g1", true);
        app.db
            .exec("UPDATE nodes SET online=0 WHERE id='n1'", &[])
            .unwrap();
        assert_eq!(guard_answer(&app, "g1", &on), (true, false));
        guard_watch().lock().unwrap().get_mut("g1").unwrap().seen_on = now() - GUARD_GIVE_UP - 1;
        assert_eq!(guard_answer(&app, "g1", &on), (false, false));
        assert!(!guard_wanted(&app, "g1"));
        assert!(app.db.get("fw_guard_note_g1").contains("could not reach"));
        // the server rolled back by itself: the switch goes off with its reason
        guard_switch(&app, "g1", true);
        assert_eq!(
            guard_answer(
                &app,
                "g1",
                &json!({ "on": false, "note": "rolled back: the panel did not see this server working with the firewall on" })
            ),
            (false, false)
        );
        assert!(
            !guard_wanted(&app, "g1") && app.db.get("fw_guard_note_g1").starts_with("rolled back")
        );
        // the panel's own server has its own switch
        guard_switch(&app, "local", true);
        assert!(guard_wanted(&app, "local"));
    }
}
