//! The logs, without the secrets in them
use super::*;

// ---------------------------------------------------------------- live logs (journald) for the dashboard
/// { server: id ("" or "local" = the panel's own) | "all" }: empties the logs of one server, or of every one. The panel's
/// own at once, the others with the answer to their next report.
pub(super) async fn clear_logs(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    let which = b["server"].as_str().unwrap_or("");
    let here = ["", "local", "all"].contains(&which);
    let there: Vec<String> = crate::agents::servers(&app)
        .into_iter()
        .map(|s| s.id)
        .filter(|id| which == "all" || id == which)
        .collect();
    if !here && there.is_empty() {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    if !there.is_empty() {
        use crate::agents::upkeep;
        upkeep::order(&app, &there, upkeep::LOGS, upkeep::now_ms());
        there.iter().for_each(|s| crate::agents::forget_logs(s));
    }
    if here {
        let r = tokio::task::spawn_blocking(crate::journal::clear)
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        if let Err(e) = r {
            eprintln!("logs: {}", e);
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "some logs could not be cleared (the program log says which)",
            );
        }
    }
    match which {
        "all" => crate::events::did(&app, "", "logs_all"),
        "" => crate::events::did(&app, "local", "logs"),
        id => crate::events::did(&app, id, "logs"),
    }
    Json(json!({ "ok": true, "later": there.len() })).into_response()
}

/// `src` is a key of SERVICES, "all" (all of these) or "system" (everything this machine logs); returns the newest `n`
/// lines, oldest first
pub(super) async fn logs(
    State(app): St,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    guard!(app, h, "admin");
    let src = q.get("src").cloned().unwrap_or_else(|| "all".to_string());
    let n: usize = q.get("n").and_then(|x| x.parse().ok()).unwrap_or(300);
    let n = n.clamp(20, 2000);
    let units: Vec<&str> = SERVICES
        .iter()
        .chain(LOGGED)
        .filter(|(k, _)| src == "all" || *k == src)
        .map(|(_, u)| *u)
        .collect();
    if units.is_empty() && src != "system" {
        return err(StatusCode::BAD_REQUEST, "unknown source");
    }
    // another server: the warnings and errors its agent reported (3.58.1)
    if let Some(sid) = q
        .get("server")
        .filter(|x| !x.is_empty() && x.as_str() != "local")
    {
        let mut lines = crate::agents::agent_log_lines(sid);
        if let Some(a) = lines.as_array_mut() {
            redact_lines(&app, a);
        }
        return Json(json!({ "src": src, "server": sid, "lines": lines })).into_response();
    }
    let units: Vec<String> = units.iter().map(|u| u.to_string()).collect();
    let mut lines = tokio::task::spawn_blocking(move || journal(&units, n, false))
        .await
        .unwrap_or_default();
    mark_restart_noise(
        &mut lines,
        app.env.get("PANEL_PORT").map(|s| s.trim()).unwrap_or(""),
    );
    redact_lines(&app, &mut lines);
    Json(json!({ "src": src, "lines": lines })).into_response()
}

/// 3.77.1: Caddy's «connection refused» to the panel's own port (and «aborting with incomplete response») in the
/// seconds the panel restarts (an update, a restart from the panel): not a fault. Such a line is kept in the log but
/// marked `restart` and lowered to info, so the dashboard never counts it as an error. A refusal far from any
/// restart of the panel stays an error (the panel really is down).
pub fn mark_restart_noise(lines: &mut [Value], panel_port: &str) {
    let restarts: Vec<i64> = lines
        .iter()
        .filter(|l| {
            let m = l["m"].as_str().unwrap_or("");
            m.contains("kanki-panel.service")
                && [
                    "Stopping",
                    "Stopped",
                    "Deactivated",
                    "Started",
                    "Scheduled restart",
                ]
                .iter()
                .any(|k| m.contains(k))
        })
        .filter_map(|l| l["ts"].as_i64())
        .collect();
    if restarts.is_empty() {
        return;
    }
    let own = if panel_port.is_empty() {
        String::new()
    } else {
        format!("127.0.0.1:{}", panel_port)
    };
    for l in lines.iter_mut() {
        if !l["u"].as_str().unwrap_or("").starts_with("caddy") {
            continue;
        }
        let m = l["m"].as_str().unwrap_or("");
        let refused =
            m.contains("connect: connection refused") && (own.is_empty() || m.contains(&own));
        if !(refused || m.contains("aborting with incomplete response")) {
            continue;
        }
        let ts = l["ts"].as_i64().unwrap_or(0);
        if restarts.iter().any(|r| ts >= r - 15 && ts <= r + 60) {
            l["p"] = json!(6);
            l["restart"] = json!(true);
        }
    }
}

/// The panel's own secrets (settings, env): never shown in a log line, whatever printed them
pub fn known_secrets(app: &App) -> Vec<String> {
    let mut v: Vec<String> = SECRET_SETTINGS
        .iter()
        .map(|k| app.db.get(k))
        .filter(|s| s.trim().len() >= 8)
        .collect();
    for k in ["NODE_TOKEN", "HY2_SECRET", "HY2_OBFS", "KANKI_MASTER_KEY"] {
        if let Some(x) = app.env.get(k).filter(|x| x.trim().len() >= 8) {
            v.push(x.trim().to_string());
        }
    }
    // the VPN servers' shared tokens
    v.extend(
        app.db
            .nodes()
            .into_iter()
            .map(|n| n.token)
            .filter(|t| t.trim().len() >= 8),
    );
    v
}

/// The settings that hold secrets (masked in logs and answers, sealed at rest)
pub const SECRET_SETTINGS: &[&str] = &[
    "totp_secret",
    "totp_pending",
    "sub_link_key",
    "bot_token",
    "mon_token",
    "tgb_pass",
    "toncenter_key",
    "card_number",
    "cred_key",
    "tun_removed_tok",
    "node_sig",
    "mig_pass",
    "mig_cmd",
];

pub(super) fn redact_lines(app: &App, lines: &mut [Value]) {
    let known = known_secrets(app);
    for l in lines.iter_mut() {
        if let Some(m) = l["m"].as_str() {
            let r = crate::util::redact(m, &known);
            l["m"] = json!(r);
        }
    }
}

/// The last `n` lines of these units' journal as [{ts, p, u, m}] (`warnings`: warnings and errors only)
pub fn journal(units: &[String], n: usize, warnings: bool) -> Vec<Value> {
    let mut args: Vec<String> = vec![
        "--no-pager".into(),
        "-o".into(),
        "json".into(),
        "-n".into(),
        n.to_string(),
    ];
    if warnings {
        args.extend([
            "-p".to_string(),
            "warning".to_string(),
            "--since".to_string(),
            "-24h".to_string(),
        ]);
    }
    for u in units {
        args.push("-u".into());
        args.push(u.to_string());
    }
    let argv: Vec<&str> = args.iter().map(|a| a.as_str()).collect();
    let (ok, text) = crate::sys::run("journalctl", &argv, 30);
    if !ok {
        eprintln!("logs: journalctl failed: {}", crate::sys::last_line(&text));
        return vec![
            json!({ "ts": 0, "p": 3, "u": "kanki", "m": format!("the journal could not be read: {}", crate::sys::last_line(&text)) }),
        ];
    }
    let mut lines: Vec<Value> = Vec::new();
    for l in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(l) else {
            continue;
        };
        let msg = match &v["MESSAGE"] {
            Value::String(s) => s.clone(),
            Value::Array(a) => {
                let b: Vec<u8> = a
                    .iter()
                    .filter_map(|x| x.as_u64())
                    .map(|x| x as u8)
                    .collect();
                String::from_utf8_lossy(&b).to_string()
            }
            _ => continue,
        };
        let prio: i64 = v["PRIORITY"]
            .as_str()
            .and_then(|x| x.parse().ok())
            .unwrap_or(6);
        let ts: i64 = v["__REALTIME_TIMESTAMP"]
            .as_str()
            .and_then(|x| x.parse::<i64>().ok())
            .unwrap_or(0)
            / 1_000_000;
        let unit = v["_SYSTEMD_UNIT"]
            .as_str()
            .or(v["SYSLOG_IDENTIFIER"].as_str())
            .unwrap_or("")
            .to_string();
        lines.push(json!({ "ts": ts, "p": prio, "u": unit, "m": msg.chars().take(400).collect::<String>() }));
    }
    lines
}

// ---------------------------------------------------------------- Telegram sales bot
/// The first 6 and last 4 characters of a secret, by character (a byte cut inside a multi-byte one would panic)
pub(super) fn mask(t: &str) -> String {
    let c: Vec<char> = t.chars().collect();
    if c.len() > 10 {
        format!(
            "{}…{}",
            c[..6].iter().collect::<String>(),
            c[c.len() - 4..].iter().collect::<String>()
        )
    } else {
        String::new()
    }
}
