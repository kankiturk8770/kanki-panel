//! The bot against a fake Telegram (and a fake chain): what people tap and type goes in, what the bot sends and writes comes
//! out. One file a theme; this one is what they share.
use super::*;

mod buying;
mod carried;
mod customers;
mod delivery;
mod gifts;
mod look;
mod owner;
mod paying;
mod refresh;
mod telegram;
mod tour;
mod trials;

/// Every call the bot made to Telegram: (method, body)
type Log = Arc<Mutex<Vec<(String, Value)>>>;

const ADMIN: i64 = 9000;

/// What Telegram's HTML parser accepts (Bot API «HTML style»): only its tags, properly nested, no entity inside
/// `<code>` / `<pre>`, no `<pre>` or second quote inside a `<blockquote>`, and every `&` one of its escapes.
/// Err says what Telegram would answer «400 Bad Request: can't parse entities» to.
fn tg_html_ok(s: &str) -> Result<(), String> {
    const TAGS: &[&str] = &[
        "b",
        "strong",
        "i",
        "em",
        "u",
        "ins",
        "s",
        "strike",
        "del",
        "code",
        "pre",
        "a",
        "blockquote",
        "tg-spoiler",
        "tg-emoji",
    ];
    let mut stack: Vec<String> = vec![];
    let mut rest = s;
    while let Some(i) = rest.find(['<', '&', '>']) {
        let (c, after) = (rest.as_bytes()[i], &rest[i + 1..]);
        if c == b'>' {
            return Err(format!(
                "a bare '>' at …{}",
                rest[i..].chars().take(20).collect::<String>()
            ));
        }
        if c == b'&' {
            let ok = ["lt;", "gt;", "amp;", "quot;"]
                .iter()
                .any(|e| after.starts_with(e))
                || after
                    .strip_prefix('#')
                    .and_then(|d| d.split_once(';'))
                    .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|x| x.is_ascii_digit()));
            if !ok {
                return Err(format!(
                    "a bare '&' at …{}",
                    rest[i..].chars().take(20).collect::<String>()
                ));
            }
            rest = after;
            continue;
        }
        let Some(end) = after.find('>') else {
            return Err("a '<' that never closes".into());
        };
        let tag = &after[..end];
        rest = &after[end + 1..];
        if let Some(name) = tag.strip_prefix('/') {
            match stack.pop() {
                Some(open) if open == name => continue,
                other => return Err(format!("</{}> closes {:?}", name, other)),
            }
        }
        let (name, attrs) = tag.split_once(' ').unwrap_or((tag, ""));
        if !TAGS.contains(&name) {
            return Err(format!("<{}> is not a Telegram tag", name));
        }
        match name {
            "blockquote" if !attrs.is_empty() && attrs.trim() != "expandable" => {
                return Err(format!("<blockquote {}>", attrs))
            }
            "a" if !attrs.starts_with("href=\"") => return Err("<a> without href".into()),
            "tg-emoji" if !attrs.starts_with("emoji-id=\"") => {
                return Err("<tg-emoji> without emoji-id".into())
            }
            "a" | "tg-emoji" => {}
            _ if !attrs.is_empty() && name != "blockquote" => {
                return Err(format!("<{}> takes no attributes", name))
            }
            _ => {}
        }
        if stack.iter().any(|t| t == "code" || t == "pre") {
            return Err(format!("<{}> inside <code>/<pre>", name));
        }
        if stack.iter().any(|t| t == "blockquote") && (name == "pre" || name == "blockquote") {
            return Err(format!("<{}> inside <blockquote>", name));
        }
        stack.push(name.to_string());
    }
    if !stack.is_empty() {
        return Err(format!("left open: {:?}", stack));
    }
    Ok(())
}

async fn fake_telegram() -> (String, Log) {
    let log: Log = Arc::new(Mutex::new(vec![]));
    let l2 = log.clone();
    let router = axum::Router::new().route(
        "/:bot/:method",
        axum::routing::post(
            move |axum::extract::Path((_bot, m)): axum::extract::Path<(String, String)>,
                  body: String| {
                let l = l2.clone();
                async move {
                    let mut v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    // the right-to-left marks (`rtl_lines`) are counted apart, so the texts compare as written
                    for k in ["text", "caption"] {
                        if let Some(t) = v[k].as_str().map(|t| t.to_string()) {
                            v["_rlm"] = json!(t.matches(RLM).count());
                            v[k] = json!(t.replace(RLM, ""));
                        }
                    }
                    let bad_edit = m == "editMessageText" && v["message_id"].as_i64() == Some(0);
                    l.lock().unwrap().push((m, v));
                    // like Telegram: a message that does not exist cannot be edited
                    axum::Json(if bad_edit {
                        json!({"ok": false})
                    } else {
                        json!({"ok": true, "result": {"message_id": 7}})
                    })
                }
            },
        ),
    );
    (serve(router).await, log)
}

/// A server of the test on a free port: its address
async fn serve(router: axum::Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
    format!("http://{}", addr)
}

fn bot_at(app: Arc<App>, api: &str, token: &str) -> Bot {
    Bot::with(app, token.into(), vec![ADMIN], api.into())
}

/// A bot with the trial on and the card open
async fn bot() -> (Arc<Bot>, Log) {
    let (api, log) = fake_telegram().await;
    let bot = Arc::new(bot_at(crate::test_app(), &api, "TEST"));
    for (k, v) in [
        ("trial_on", "1"),
        ("card_on", "1"),
        ("card_number", "6037000011112222"),
        ("card_holder", "Kanki"),
    ] {
        bot.db().set(k, v);
    }
    (bot, log)
}

/// Today's prices as they were read last: 271,500 toman a dollar, 1.17 $ a TON
fn prices(bot: &Bot) {
    for (k, v) in [
        ("rate_usd_toman", "271500".to_string()),
        ("rate_ton_usd", "1.17".into()),
        ("rate_at", now().to_string()),
        ("rate_src", "Exir".into()),
    ] {
        bot.db().set(k, &v);
    }
}

/// Somebody who used the bot before: their first name, @username and the name of their accounts
fn meet(bot: &Bot, id: i64, name: &str) {
    let low = name.to_lowercase();
    let f = json!({"id": id, "first_name": name, "username": low});
    bot.touch(id, &f, 0);
    bot.db()
        .exec(
            "UPDATE bot_users SET cfg_name=?1 WHERE tg_id=?2",
            &[&low, &id],
        )
        .unwrap();
}

/// A person as Telegram names them: as the bot knows them, else a newcomer called Ali
fn person(bot: &Bot, id: i64) -> Value {
    let known: Option<(String, String)> = bot
        .db()
        .rows(
            "SELECT COALESCE(name,''), COALESCE(uname,'') FROM bot_users WHERE tg_id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
        .pop();
    let (name, uname) = known.unwrap_or_else(|| ("Ali".into(), "ali".into()));
    json!({"id": id, "first_name": name, "username": uname})
}

async fn tap(bot: &Bot, id: i64, data: &str) {
    tap_id(bot, id, data, "q").await
}

async fn tap_id(bot: &Bot, id: i64, data: &str, qid: &str) {
    bot.on_callback(&json!({"id": qid, "from": person(bot, id), "data": data, "message": {"message_id": 5, "chat": {"id": id}}})).await;
}

async fn say(bot: &Bot, id: i64, text: &str) {
    bot.on_message(&json!({"from": person(bot, id), "chat": {"id": id}, "text": text}))
        .await;
}

/// A photo sent to the bot: `name` is Telegram's own id of the picture, `size` its bytes
async fn photo(bot: &Bot, id: i64, name: &str, size: i64) {
    bot.on_message(&json!({"from": person(bot, id), "chat": {"id": id}, "photo": [{"file_id": "small"},
        {"file_id": format!("f-{}", name), "file_unique_id": name, "width": 720, "height": 1280, "file_size": size}]})).await;
}

/// A receipt nobody sent before
async fn receipt(bot: &Bot, id: i64) {
    static N: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    photo(bot, id, &format!("R{}", n), 50_000 + n).await
}

/// A server with AmneziaWG and Hysteria2
fn server(bot: &Bot) {
    let info = r#"{"awg_pub":"YXdncHViYXdncHViYXdncHViYXdncHViYXdncHViYXc=","awg_port":"51821","hy2_port":"8443"}"#;
    bot.db().exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online) VALUES('de','DE','https://x','198.51.100.8','t','custom',?1,1)", &[&info]).unwrap();
}

/// A plan of 30 days for one user on sale
fn plan(bot: &Bot, service: &str, gb: f64, price: i64) -> i64 {
    let db = bot.db();
    db.with(|c| {
        c.execute(
            "INSERT INTO plans(name,days,gb,toman,conns,active,service) VALUES(?1,30,?2,?3,1,1,?4)",
            rusqlite::params![format!("{} {}", service, gb), gb, price, service],
        )
        .unwrap();
        c.last_insert_rowid()
    })
}

/// An account of `tg` as a purchase of tier `service` makes it (`notes` "trial" = a free trial)
fn account(bot: &Bot, tg: i64, service: &str, notes: &str) -> User {
    let db = bot.db();
    let u = db
        .create_user(
            "auto",
            20.0,
            30,
            1,
            &db.service_protocols(service),
            "",
            notes,
            tg,
        )
        .unwrap();
    db.exec("UPDATE users SET tier=?1 WHERE id=?2", &[&service, &u.id])
        .unwrap();
    db.user(u.id).unwrap()
}

/// An order in the database, whatever its state
fn order(bot: &Bot, tg: i64, plan: i64, kind: &str, target: i64, status: &str) -> i64 {
    bot.db().with(|c| {
        c.execute("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,created) VALUES(?1,?2,?3,?4,'card','1',?5,'',?6)",
            rusqlite::params![tg, plan, kind, target, status, now()]).unwrap();
        c.last_insert_rowid()
    })
}

fn last_order(bot: &Bot, tg: i64) -> Order {
    let id = bot.db().with(|c| {
        c.query_row("SELECT MAX(id) FROM orders WHERE tg_id=?1", [tg], |r| {
            r.get(0)
        })
        .unwrap()
    });
    bot.order(id).unwrap()
}

fn orders_of(bot: &Bot, tg: i64) -> i64 {
    bot.db()
        .with(|c| {
            c.query_row("SELECT COUNT(*) FROM orders WHERE tg_id=?1", [tg], |r| {
                r.get(0)
            })
        })
        .unwrap()
}

/// A plan chosen and paid by card, up to its receipt: the order that waits
async fn by_card(bot: &Bot, tg: i64, plan: i64, renew: i64) -> i64 {
    tap(bot, tg, &format!("pl:{}:{}", plan, renew)).await;
    tap(bot, tg, "pay:card").await;
    receipt(bot, tg).await;
    last_order(bot, tg).id
}

fn count(log: &Log, m: &str, chat: i64) -> usize {
    log.lock()
        .unwrap()
        .iter()
        .filter(|(x, v)| x == m && v["chat_id"].as_i64() == Some(chat))
        .count()
}

/// The last message sent to `chat` or changed there
fn last_msg(log: &Log, chat: i64) -> Value {
    const SAID: [&str; 4] = [
        "sendMessage",
        "editMessageText",
        "sendPhoto",
        "editMessageCaption",
    ];
    log.lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(m, v)| SAID.contains(&m.as_str()) && v["chat_id"].as_i64() == Some(chat))
        .map(|x| x.1.clone())
        .unwrap_or_default()
}

fn last(log: &Log, chat: i64) -> String {
    let v = last_msg(log, chat);
    v["text"]
        .as_str()
        .or(v["caption"].as_str())
        .unwrap_or("")
        .to_string()
}

/// A text as it is read: without the marks that keep its directions
fn plain(t: &str) -> String {
    t.replace(['\u{2066}', '\u{2069}', '\u{200F}'], "")
}

/// The rows of the keyboard of the last message to `chat`
fn last_kb(log: &Log, chat: i64) -> Vec<Vec<Value>> {
    last_msg(log, chat)["reply_markup"]["inline_keyboard"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|r| r.as_array().cloned().unwrap_or_default())
        .collect()
}

/// What a button does: its data, or the address or the text it carries
fn does(b: &Value) -> String {
    for x in [&b["callback_data"], &b["web_app"]["url"], &b["url"]] {
        if let Some(t) = x.as_str() {
            return t.into();
        }
    }
    let copy = b["copy_text"]["text"].as_str();
    copy.map(|t| format!("copy:{}", t)).unwrap_or_default()
}

/// The buttons of the last message to `chat`: (text, what it does, colour)
fn buttons(log: &Log, chat: i64) -> Vec<(String, String, String)> {
    last_kb(log, chat)
        .iter()
        .flatten()
        .map(|b| {
            (
                b["text"].as_str().unwrap_or("").to_string(),
                does(b),
                b["style"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn has(log: &Log, chat: i64, data: &str) -> bool {
    buttons(log, chat).iter().any(|b| b.1 == data)
}

/// The answers Telegram got for one tap
fn answers(log: &Log, qid: &str) -> Vec<String> {
    log.lock()
        .unwrap()
        .iter()
        .filter(|(m, v)| m == "answerCallbackQuery" && v["callback_query_id"] == qid)
        .map(|(_, v)| v["text"].as_str().unwrap_or("").to_string())
        .collect()
}

fn accounts(bot: &Bot, tg: i64) -> Vec<(i64, String, String)> {
    let mut v: Vec<_> = bot
        .db()
        .users_of_tg(tg)
        .into_iter()
        .map(|u| (u.id, u.username, u.notes))
        .collect();
    v.sort();
    v
}

/// Every page that can be reached from `start` by tapping (`skip` = the data not to tap): each tap does something, each
/// text is what Telegram takes, and no button carries more than it may
async fn walk(bot: &Bot, log: &Log, who: i64, start: &str, skip: &[&str]) -> Vec<String> {
    let mut todo = vec![start.to_string()];
    let mut seen: Vec<String> = vec![];
    while let Some(d) = todo.pop() {
        if seen.contains(&d) || skip.iter().any(|s| d.starts_with(s)) {
            continue;
        }
        seen.push(d.clone());
        assert!(seen.len() < 2000, "no end to the pages");
        let from = log.lock().unwrap().len();
        tap(bot, who, &d).await;
        let new = log.lock().unwrap()[from..].to_vec();
        let said = |v: &Value| v["text"].as_str().is_some_and(|t| !t.is_empty());
        assert!(
            new.iter()
                .any(|(m, v)| m != "answerCallbackQuery" || said(v)),
            "a dead button: {}",
            d
        );
        for (m, v) in &new {
            if v["parse_mode"] == "HTML" {
                let t = v["text"].as_str().or(v["caption"].as_str()).unwrap_or("");
                if let Err(e) = tg_html_ok(t) {
                    panic!("{} after {}: {}\n{}", m, d, e, t);
                }
                assert!(t.chars().count() <= 4096, "{}: too long", d);
            }
            let rows = v["reply_markup"]["inline_keyboard"].as_array().cloned();
            for b in rows
                .unwrap_or_default()
                .iter()
                .flat_map(|r| r.as_array())
                .flatten()
            {
                assert!(!b["text"].as_str().unwrap_or("").is_empty(), "{}: {}", d, b);
                if let Some(x) = b["callback_data"].as_str() {
                    assert!(x.len() <= 64 && !x.starts_with('@'), "{}: {}", d, x);
                    todo.push(x.into());
                }
            }
        }
    }
    seen
}
