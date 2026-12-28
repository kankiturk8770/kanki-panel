//! Alerts about something that was deleted: they end with it. Nobody looks at a deleted server any more, so its message
//! would say «still going on» for ever
use super::*;

/// Is what the alert `key` was about out of the panel? A server that is only switched off, and a tunnel while the
/// controller does not answer, are not
fn is_gone(app: &App, key: &str) -> bool {
    let Some((kind, id)) = key.split_once(':') else {
        return false;
    };
    match kind {
        "node" => match app.db.read_nodes() {
            Ok(v) => !v.iter().any(|n| n.id == id),
            Err(e) => {
                eprintln!("report bot: {}", e);
                false
            }
        },
        "ts" => {
            let sid = crate::tunnelapi::server_id(id);
            match crate::agents::read_servers(app) {
                Ok(v) => sid != "local" && !v.iter().any(|s| s.id == sid),
                Err(e) => {
                    eprintln!("report bot: {}", e);
                    false
                }
            }
        }
        _ => {
            let s = crate::tunnelapi::snapshot();
            s.at > 0 && s.error.is_empty() && !s.tunnels.iter().any(|t| t.id == id)
        }
    }
}

/// The incidents of what was deleted leave the memory; the message of one that still lasted says so
pub(super) async fn drop_gone(
    app: &App,
    bot: Option<&Mon>,
    live: &mut HashMap<String, Incident>,
    t: i64,
) {
    let gone: Vec<String> = live.keys().filter(|k| is_gone(app, k)).cloned().collect();
    for key in gone {
        let Some(x) = live.remove(&key).filter(|x| x.over == 0) else {
            continue;
        };
        if let Some(m) = bot {
            m.edit(&x.msgs, &deleted_text(&x.name, t)).await;
        }
    }
}

fn deleted_text(name: &str, t: i64) -> String {
    format!("⚪️ <b>{}</b> از پنل حذف شد · {}", esc(name), hm(t))
}
