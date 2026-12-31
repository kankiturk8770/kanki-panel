//! The values AmneziaWG shares between a server and its users (`awgconf`): changed from the panel on one server, and
//! brought to the newest generation by itself, once on every server (4.6.7).
use crate::api::err;
use crate::awgconf::{self, Set};
use crate::db::Node;
use crate::guard;
use crate::App;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

type St = State<Arc<App>>;

pub fn router() -> Router<Arc<App>> {
    Router::new().route("/api/servers/:id/awg", post(change))
}

/// The set a request asks for: `gen` = a new one for apps of that AmneziaWG generation, `params` = these values
fn wanted(b: &Value) -> Result<Set, String> {
    if !b["gen"].is_null() {
        return match b["gen"].as_u64() {
            Some(g @ 1..=3) => Ok(awgconf::fresh(g as u8)),
            _ => Err("gen: 1, 2 or 3".into()),
        };
    }
    let mut s: Set = serde_json::from_value(b["params"].clone())
        .map_err(|_| "params: an object of AmneziaWG values".to_string())?;
    s.retain(|_, v| {
        *v = v.trim().to_string();
        !v.is_empty()
    });
    awgconf::check_set(&s)?;
    // (a hidden header is WireGuard's own number, with or without a line that says so)
    let bare = !s.contains_key("H1") && !s.contains_key("HeaderProtectionKey");
    if bare || ["S1", "S2"].iter().any(|k| !s.contains_key(*k)) {
        return Err("S1, S2 and H1 to H4 are needed: without them it is plain WireGuard".into());
    }
    Ok(s)
}

/// Asks server `n` something about its AmneziaWG (`apply::set_awg`)
async fn ask(app: &Arc<App>, n: &Node, body: &Value) -> Result<(), String> {
    if n.id == "local" {
        return crate::apply::set_awg(app, body).await;
    }
    match crate::nodecall::remote_post_json(app, n, "/agent/awg", body).await {
        Some(v) if v["ok"].as_bool() == Some(true) => Ok(()),
        Some(v) => Err(v["error"].as_str().unwrap_or("it refused").to_string()),
        None => Err("the server did not answer".to_string()),
    }
}

/// Gives server `n` these values. The server tries them out before it takes them; every AmneziaWG config made for it
/// until now stops working.
async fn give(app: &Arc<App>, n: &Node, set: &Set) -> Result<(), String> {
    ask(app, n, &json!({ "params": set })).await?;
    // the configs are made from what the server says: read again now, not at the next round
    let info = if n.id == "local" {
        Some(crate::apply::local_info_async(app).await)
    } else {
        crate::nodecall::remote_info(app, &n.address, &n.token, n.insecure).await
    };
    if let Some(info) = info {
        if let Err(e) = app.db.exec(
            "UPDATE nodes SET info=?1 WHERE id=?2",
            &[&info.to_string(), &n.id],
        ) {
            eprintln!("servers: the info of {} was not saved: {}", n.name, e);
        }
    }
    crate::events::acted(app, &n.id, "cores");
    crate::api::spawn_sync(app);
    Ok(())
}

/// The admin's change on one server: other values, or (`renew`) its AmneziaWG brought up to date
async fn change(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    let nid = match crate::servers::node_of_key(&app, &id) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let Some(n) = app.db.node(&nid) else {
        return err(StatusCode::NOT_FOUND, "unknown server");
    };
    if b["renew"].as_bool() == Some(true) {
        return match ask(&app, &n, &json!({ "renew": true })).await {
            Ok(()) => {
                crate::events::acted(&app, &id, "cores");
                crate::api::spawn_sync(&app);
                Json(json!({ "ok": true })).into_response()
            }
            Err(e) => err(StatusCode::BAD_GATEWAY, &e),
        };
    }
    let set = match wanted(&b) {
        Ok(s) => s,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let level = crate::api::node_info(&n)["awg_level"].as_u64().unwrap_or(0);
    let need = u64::from(awgconf::generation(&set));
    if level == 0 {
        return err(
            StatusCode::CONFLICT,
            "AmneziaWG does not run on this server, or its agent is from before 4.3: update it first",
        );
    }
    if need > level {
        return err(
            StatusCode::CONFLICT,
            &format!("this server's AmneziaWG knows generation {} at most, these values need {}: update its AmneziaWG first", level, need),
        );
    }
    if let Err(e) = give(&app, &n, &set).await {
        return err(StatusCode::BAD_GATEWAY, &e);
    }
    // what the admin chose stays
    settled(&app, &n.id);
    Json(json!({ "ok": true, "params": set })).into_response()
}

// ------------------------------------------------------------------ the newest generation, by itself

/// Setting: the servers (node ids) whose values are settled, by the change below or by the admin's own. Each is changed
/// by itself once and never again.
const SETTLED: &str = "awg_settled";
/// Setting: the servers whose values just changed by themselves, (name, when): the owner is told in the bot
const NEWS: &str = "awg_news";
/// How often the servers are looked at, and how long one that refused is left alone at most
const EVERY: u64 = 60;
const LONGEST_WAIT: i64 = 6 * 3600;
/// The owner is told when no other server followed for this long
const QUIET: i64 = 180;

/// Held across every read-change-write of the two settings
fn edit() -> MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

fn settled(app: &App, nid: &str) {
    let _edit = edit();
    let mut l: Vec<String> = app.db.json(SETTLED);
    if !l.iter().any(|x| x == nid) {
        l.push(nid.to_string());
        app.db.save_json(SETTLED, &l);
    }
}

/// Does this server have older values than its AmneziaWG (and every current app) knows?
fn due(n: &Node, info: &Value, off: bool, settled: &[String]) -> bool {
    let has: Vec<(String, String)> =
        serde_json::from_value(info["awg"].clone()).unwrap_or_default();
    let has: Set = has.into_iter().collect();
    n.enabled
        && n.online
        && !off
        && !has.is_empty()
        && !settled.contains(&n.id)
        && info["awg_level"].as_u64().unwrap_or(0) >= u64::from(awgconf::NEWEST)
        && awgconf::generation(&has) < awgconf::NEWEST
}

/// The servers whose values change now
fn all_due(app: &App) -> Vec<Node> {
    let off = crate::cores::load_effective(app);
    let settled: Vec<String> = app.db.json(SETTLED);
    let is_off = |n: &Node| off.get(&n.id).is_some_and(|l| l.iter().any(|c| c == "awg"));
    app.db
        .nodes()
        .into_iter()
        .filter(|n| due(n, &crate::api::node_info(n), is_off(n), &settled))
        .collect()
}

/// 4.6.7: AmneziaWG of the first two generations is recognised and dropped by the filters it is made for, so every
/// server that can gets a set of the newest one, once. The files its users have stop working; the owner is told in the
/// bot, with the message that asks the customers to take new ones.
pub async fn renew_awg_loop(app: Arc<App>) {
    // node id -> (how often it refused, when it is asked again)
    let mut refused: HashMap<String, (u32, i64)> = HashMap::new();
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(EVERY)).await;
        if crate::migrate::frozen() {
            continue;
        }
        for n in all_due(&app) {
            let now = crate::util::now();
            if refused.get(&n.id).is_some_and(|(_, again)| now < *again) {
                continue;
            }
            match give(&app, &n, &awgconf::fresh(awgconf::NEWEST)).await {
                Ok(()) => {
                    eprintln!("awg: {} has values of the newest generation now", n.name);
                    settled(&app, &n.id);
                    let _edit = edit();
                    let mut news: Vec<(String, i64)> = app.db.json(NEWS);
                    news.push((n.name.clone(), now));
                    app.db.save_json(NEWS, &news);
                    refused.remove(&n.id);
                }
                Err(e) => {
                    let times = refused.get(&n.id).map_or(0, |r| r.0) + 1;
                    let wait = (300i64 << times.min(8)).min(LONGEST_WAIT);
                    eprintln!(
                        "awg: {} did not take the newest values, asked again in {} min: {}",
                        n.name,
                        wait / 60,
                        e
                    );
                    refused.insert(n.id.clone(), (times, now + wait));
                }
            }
        }
    }
}

/// The servers whose values changed by themselves and that the owner was not told of yet, once all of them are done;
/// they are told of once
pub fn take_news(app: &App, now: i64) -> Vec<String> {
    let _edit = edit();
    let news: Vec<(String, i64)> = app.db.json(NEWS);
    if news.is_empty() || news.iter().any(|(_, at)| now - at < QUIET) {
        return vec![];
    }
    app.db.save_json(NEWS, &Vec::<(String, i64)>::new());
    news.into_iter().map(|(name, _)| name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_a_whole_set_or_a_new_one() {
        for g in 1..=3u8 {
            assert_eq!(
                awgconf::generation(&wanted(&json!({ "gen": g })).unwrap()),
                g
            );
        }
        let good = json!({ "params": { "Jc": " 4 ", "S1": "15", "S2": "80", "S3": "", "H1": "5", "H2": "6", "H3": "7", "H4": "8" } });
        let s = wanted(&good).unwrap();
        assert_eq!((s["Jc"].as_str(), s.contains_key("S3")), ("4", false));
        for bad in [
            json!({}),
            json!({ "gen": 4 }),
            json!({ "gen": "x" }),
            json!({ "params": [1] }),
            json!({ "params": { "Jc": "4" } }),
            json!({ "params": { "S1": "15", "S2": "71", "H1": "5", "H2": "6", "H3": "7", "H4": "8" } }),
            json!({ "params": { "PostUp": "x", "S1": "15", "S2": "80", "H1": "5", "H2": "6", "H3": "7", "H4": "8" } }),
        ] {
            assert!(wanted(&bad).is_err(), "{}", bad);
        }
    }

    /// Only a server that runs, can, and was never settled; and what the admin chose afterwards is not touched again
    #[test]
    fn a_server_gets_the_newest_values_once() {
        let app = crate::test_app();
        let info = |level: u64, gen: u8| {
            let awg: Vec<(String, String)> = awgconf::fresh(gen).into_iter().collect();
            json!({ "awg_level": level, "awg": awg }).to_string()
        };
        for (id, online, enabled, level, gen) in [
            ("old", 1, 1, 3, 1),
            ("second", 1, 1, 3, 2),
            ("new", 1, 1, 3, 3),
            ("cannot", 1, 1, 2, 1),
            ("away", 0, 1, 3, 1),
            ("off", 1, 0, 3, 1),
            ("without", 1, 1, 3, 1),
        ] {
            app.db.exec(
                "INSERT INTO nodes(id,name,address,endpoint,token,online,enabled,info) VALUES(?1,?1,'','','',?2,?3,?4)",
                &[&id, &online, &enabled, &info(level, gen)],
            )
            .unwrap();
        }
        crate::cores::set(&app, "without", "awg", true).unwrap();
        let ids = || {
            let mut l: Vec<String> = all_due(&app).into_iter().map(|n| n.id).collect();
            l.sort();
            l
        };
        assert_eq!(ids(), ["old", "second"]);
        settled(&app, "old");
        settled(&app, "old");
        assert_eq!(ids(), ["second"]);
        assert_eq!(app.db.json::<Vec<String>>(SETTLED), ["old"]);
    }

    /// One message for all of them, when the last one is done, and only once
    #[test]
    fn the_owner_is_told_once() {
        let app = crate::test_app();
        assert!(take_news(&app, 1000).is_empty());
        app.db.save_json(
            NEWS,
            &vec![("DE".to_string(), 1000i64), ("FR".to_string(), 1100)],
        );
        assert!(take_news(&app, 1100 + QUIET - 1).is_empty());
        assert_eq!(take_news(&app, 1100 + QUIET), ["DE", "FR"]);
        assert!(take_news(&app, 9999).is_empty());
    }
}
