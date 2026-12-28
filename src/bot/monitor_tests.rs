//! Tests of `monitor`
use super::*;

type Log = Arc<Mutex<Vec<(String, Value)>>>;

async fn fake() -> (String, Log) {
    fake_failing(0).await
}

/// A Telegram that refuses the first `fail` messages sent (as when it is down), then takes everything
async fn fake_failing(fail: usize) -> (String, Log) {
    let log: Log = Arc::new(Mutex::new(vec![]));
    let l2 = log.clone();
    let left = Arc::new(std::sync::atomic::AtomicUsize::new(fail));
    let r = axum::Router::new().route("/:bot/:method", axum::routing::post(move |axum::extract::Path((_b, m)): axum::extract::Path<(String, String)>, axum::Json(v): axum::Json<Value>| {
            let (l, left) = (l2.clone(), left.clone());
            async move {
                let refuse = m == "sendMessage" && {
                    use std::sync::atomic::Ordering::SeqCst;
                    let mut x = left.load(SeqCst);
                    loop {
                        let Some(next) = x.checked_sub(1) else { break false };
                        match left.compare_exchange(x, next, SeqCst, SeqCst) {
                            Ok(_) => break true,
                            Err(now) => x = now,
                        }
                    }
                };
                l.lock().unwrap().push((m, v));
                if refuse {
                    return axum::Json(json!({"ok": false, "error_code": 400, "description": "Bad Request: chat not found"}));
                }
                axum::Json(json!({"ok": true, "result": {"message_id": 5}}))
            }
        }));
    let lis = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = lis.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(lis, r).await.unwrap() });
    (format!("http://{}", addr), log)
}

#[tokio::test]
async fn only_the_owners_get_reports_and_its_token_is_its_own() {
    let app = crate::test_app();
    app.db.set("bot_token", "111:sales");
    app.db.set("bot_admins", "10,11");
    // no token, or the sales bot's own token: no report bot
    assert!(Mon::new(app.clone()).is_none());
    app.db.set("mon_token", "111:sales");
    assert!(Mon::new(app.clone()).is_none());
    app.db.set("mon_token", "222:report");
    // its admins: the sales bot's, until it has its own list
    assert_eq!(Mon::new(app.clone()).unwrap().admins, vec![10, 11]);
    app.db.set("mon_admins", "20");
    let (api, log) = fake().await;
    let m = Mon::with_api(app.clone(), &api).unwrap();
    // a stranger gets one line, an owner the report with its buttons
    m.on_update(&json!({"message": {"from": {"id": 99}, "chat": {"id": 99, "type": "private"}, "text": "/start"}})).await;
    m.on_update(&json!({"message": {"from": {"id": 20}, "chat": {"id": 20, "type": "private"}, "text": "/start"}})).await;
    let l = log.lock().unwrap().clone();
    assert!(
        l[0].1["text"].as_str().unwrap().contains("فقط برای مدیران"),
        "{:?}",
        l
    );
    assert!(l[0].1.get("reply_markup").is_none());
    assert!(l[1].1["text"].as_str().unwrap().contains("گزارش پنل"));
    // a stranger's tap changes nothing
    app.db.set("tg_alerts", "1");
    m.on_update(&json!({"callback_query": {"id": "q", "from": {"id": 99}, "message": {"chat": {"id": 99}, "message_id": 1}, "data": "m:al"}})).await;
    assert_eq!(app.db.get("tg_alerts"), "1");
    m.on_update(&json!({"callback_query": {"id": "q2", "from": {"id": 20}, "message": {"chat": {"id": 20}, "message_id": 1}, "data": "m:al"}})).await;
    assert_eq!(app.db.get("tg_alerts"), "0");
}

/// 3.85: a first alert that reached nobody is sent on the next round; a stranger is answered once an hour;
/// only a person's id is an owner; the daily report is due from 09:00 Tehran
#[tokio::test]
async fn a_lost_first_alert_is_sent_again_and_strangers_are_answered_once() {
    assert_eq!(ids("20, -100123, 0, x, 21"), vec![20, 21]);
    // 05:29 UTC is 08:59 in Tehran; 05:30 is 09:00; 20:31 UTC is 00:01 of the next Tehran day (not yet due), whose
    // report is due at its own 09:00
    const NINE: i64 = 9 * 60;
    let midnight = 1_800_000_000 - 1_800_000_000 % 86_400;
    assert_eq!(daily_day(midnight + 5 * 3600 + 29 * 60, NINE), None);
    assert_eq!(
        daily_day(midnight + 5 * 3600 + 30 * 60, NINE),
        Some(midnight / 86_400)
    );
    assert_eq!(
        daily_day(midnight + 20 * 3600 + 29 * 60, NINE),
        Some(midnight / 86_400)
    );
    assert_eq!(daily_day(midnight + 20 * 3600 + 31 * 60, NINE), None);
    assert_eq!(
        daily_day(midnight + 86_400 + 5 * 3600 + 30 * 60, NINE),
        Some(midnight / 86_400 + 1)
    );
    let app = crate::test_app();
    app.db.set("bot_token", "111:sales");
    app.db.set("mon_token", "222:report");
    app.db.set("mon_admins", "20");
    let (api, log) = fake_failing(1).await;
    let m = Mon::with_api(app.clone(), &api).unwrap();
    let mut live = HashMap::new();
    let ev = |state: u8| Ev {
        name: "نود DE".into(),
        key: "node:x".into(),
        text: "🔴 نود X آفلاین است".into(),
        state,
    };
    let t = 1_800_000_000;
    m.incident(&mut live, &ev(Ev::DOWN), t).await;
    assert!(live["node:x"].msgs.is_empty());
    m.incident(&mut live, &ev(Ev::STILL), t + 30).await;
    assert_eq!(live["node:x"].msgs, vec![(20, 5)]);
    let sends = log
        .lock()
        .unwrap()
        .iter()
        .filter(|(x, _)| x == "sendMessage")
        .count();
    assert_eq!(sends, 2, "the refused one and the one sent again");
    // a stranger: one answer, then nothing for an hour
    let n = log.lock().unwrap().len();
    for _ in 0..3 {
        m.on_update(&json!({"message": {"from": {"id": 4321}, "chat": {"id": 4321, "type": "private"}, "text": "hi"}})).await;
    }
    assert_eq!(log.lock().unwrap().len() - n, 1);
}

/// A problem is one message: sent when it starts, edited while it lasts and when it is over, and the same message
/// again when it comes back soon; never a new message for each change
#[tokio::test]
async fn one_message_per_problem_edited_until_it_is_over() {
    let app = crate::test_app();
    app.db.set("bot_token", "111:sales");
    app.db.set("mon_token", "222:report");
    app.db.set("mon_admins", "20,21");
    let (api, log) = fake().await;
    let m = Mon::with_api(app.clone(), &api).unwrap();
    let mut live = HashMap::new();
    let ev = |state: u8, text: &str| Ev {
        name: "مسیر IRAN3 ↔ TURKEY".into(),
        key: "pq:a|b".into(),
        text: text.into(),
        state,
    };
    let t = 1_800_000_000;
    m.incident(
        &mut live,
        &ev(Ev::DOWN, "🟠 مسیر IRAN3 ↔ TURKEY پر افت شده · افت 20%"),
        t,
    )
    .await;
    // the same numbers, then new numbers within a minute: nothing; after a minute: one edit of each message
    m.incident(
        &mut live,
        &ev(Ev::STILL, "🟠 مسیر IRAN3 ↔ TURKEY پر افت شده · افت 20%"),
        t + 30,
    )
    .await;
    m.incident(
        &mut live,
        &ev(Ev::STILL, "🟠 مسیر IRAN3 ↔ TURKEY پر افت شده · افت 12%"),
        t + 45,
    )
    .await;
    m.incident(
        &mut live,
        &ev(Ev::STILL, "🟠 مسیر IRAN3 ↔ TURKEY پر افت شده · افت 12%"),
        t + 70,
    )
    .await;
    m.incident(
        &mut live,
        &ev(Ev::UP, "🟢 مسیر IRAN3 ↔ TURKEY دوباره خوب شد"),
        t + 400,
    )
    .await;
    // back within 15 minutes: the same message again
    m.incident(
        &mut live,
        &ev(Ev::DOWN, "🟠 مسیر IRAN3 ↔ TURKEY پر افت شده · افت 9%"),
        t + 600,
    )
    .await;
    let l = log.lock().unwrap().clone();
    let sends = l.iter().filter(|(x, _)| x == "sendMessage").count();
    let edits: Vec<&Value> = l
        .iter()
        .filter(|(x, _)| x == "editMessageText")
        .map(|(_, v)| v)
        .collect();
    assert_eq!(sends, 2, "one message for each of the two owners: {:?}", l);
    assert_eq!(edits.len(), 6, "{:?}", l);
    assert!(
        edits[2]["text"].as_str().unwrap().contains("حل شد")
            && edits[2]["text"].as_str().unwrap().contains("7 دقیقه"),
        "{}",
        edits[2]
    );
    assert!(edits[4]["text"].as_str().unwrap().contains("هنوز برقرار"));
}

#[test]
fn a_server_alert_comes_once_after_three_bad_rounds_and_once_when_back() {
    let app = crate::test_app();
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,enabled,online,note,insecure,drain,maint,accept_all,endpoint_mode,sync_state) VALUES('n1','DE','1.2.3.4','','s',1,0,'',0,0,0,1,'custom','')", &[]).unwrap();
    let mut st = HashMap::new();
    assert!(check(&app, &mut st).is_empty());
    assert!(check(&app, &mut st).is_empty());
    let a = check(&app, &mut st);
    assert_eq!(a.len(), 1);
    assert!(a[0].state == Ev::DOWN && a[0].text.contains("آفلاین"));
    // while it lasts: the latest numbers, not a new alert
    let a = check(&app, &mut st);
    assert!(a.len() == 1 && a[0].state == Ev::STILL);
    app.db.exec("UPDATE nodes SET online=1", &[]).unwrap();
    let b = check(&app, &mut st);
    assert!(
        b.len() == 1 && b[0].state == Ev::UP && b[0].text.contains("دوباره آنلاین"),
        "{}",
        b[0].text
    );
    assert!(check(&app, &mut st).is_empty());
}

/// paused: the bot keeps its token, but no alert and no backup goes through it until it is on again
#[tokio::test]
async fn a_paused_report_bot_sends_nothing() {
    let app = crate::test_app();
    app.db.set("mon_token", "222:report");
    app.db.set("mon_admins", "20");
    let m = Mon::new(app.clone());
    assert!(awake(m.clone()).is_some());
    app.db.set(PAUSED, "1");
    assert!(awake(m.clone()).is_none());
    assert_eq!(mon_token(&app), "222:report");
    let why = send_backup(&app).await.unwrap_err();
    assert!(why.contains("paused"), "{}", why);
    app.db.set(PAUSED, "0");
    assert!(awake(m).is_some());
}

/// A server that was down is deleted: its alert says so and is over (it said «still going on» for ever); the alert of one
/// that is only switched off, and of a tunnel while the controller does not answer, stay as they are
#[tokio::test]
async fn the_alert_of_a_deleted_server_ends() {
    let app = crate::test_app();
    app.db.set("mon_token", "222:report");
    app.db.set("mon_admins", "20");
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,enabled,online) VALUES('n1','DE','1.2.3.4','','s',1,0),('n2','FI','1.2.3.5','','s',1,0)", &[]).unwrap();
    let (api, log) = fake().await;
    let m = Mon::with_api(app.clone(), &api).unwrap();
    let mut live = HashMap::new();
    let t = 1_800_000_000;
    for (key, name) in [
        ("node:n1", "نود DE"),
        ("node:n2", "نود FI"),
        ("tu:t1", "تانل X"),
    ] {
        let ev = Ev {
            key: key.into(),
            name: name.into(),
            text: format!("🔴 <b>{}</b> آفلاین است", name),
            state: Ev::DOWN,
        };
        m.incident(&mut live, &ev, t).await;
    }
    gone::drop_gone(&app, Some(&m), &mut live, t + 60).await;
    assert_eq!(live.len(), 3);
    app.db.delete_node("n1").unwrap();
    app.db.exec("UPDATE nodes SET enabled=0", &[]).unwrap();
    log.lock().unwrap().clear();
    gone::drop_gone(&app, Some(&m), &mut live, t + 90).await;
    let l = log.lock().unwrap().clone();
    assert_eq!(l.len(), 1, "{:?}", l);
    let text = l[0].1["text"].as_str().unwrap();
    assert!(l[0].0 == "editMessageText" && text.contains("نود DE") && text.contains("حذف شد"));
    assert!(!live.contains_key("node:n1") && live.len() == 2);
}
