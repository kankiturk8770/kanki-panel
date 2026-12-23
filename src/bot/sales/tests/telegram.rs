//! The bot and Telegram itself: who may write, how a tap is answered, what happens when Telegram is busy or gone
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

/// Only a person in a private chat reaches the bot: a group, a channel post or no sender does nothing
#[tokio::test]
async fn only_private_chats_reach_the_bot() {
    let (bot, log) = bot().await;
    let admin = json!({"id": ADMIN, "first_name": "Admin"});
    let group = json!({"id": -1001, "type": "supergroup"});
    bot.on_message(&json!({"from": admin, "chat": group, "text": "/start"}))
        .await;
    bot.on_message(
        &json!({"from": admin, "chat": {"id": ADMIN, "type": "channel"}, "text": "/start"}),
    )
    .await;
    bot.on_message(&json!({"from": {"id": 0}, "chat": {"id": 0}, "text": "/start"}))
        .await;
    bot.on_callback(&json!({"id": "g", "from": admin, "data": "adm", "message": {"message_id": 5, "chat": group}})).await;
    assert!(log
        .lock()
        .unwrap()
        .iter()
        .all(|x| x.0 == "answerCallbackQuery"));
    assert_eq!(
        bot.db().count("SELECT COUNT(*) FROM bot_users"),
        0,
        "nobody is recorded from a group"
    );
    say(&bot, ADMIN, "/start").await;
    assert!(has(&log, ADMIN, "adm"));
}

#[tokio::test]
async fn only_the_first_message_makes_a_newcomer() {
    let (bot, _log) = bot().await;
    assert!(bot.touch(8801, &json!({"id": 8801, "first_name": "N"}), 0));
    assert!(!bot.touch(8801, &json!({"id": 8801, "first_name": "M"}), 0));
    assert_eq!(person(&bot, 8801)["first_name"], "M");
    // someone who blocked the bot and writes again is not blocked any more
    let blocked = || bot.db().count("SELECT SUM(blocked) FROM bot_users");
    bot.mark_gone(8801, "Forbidden: bot was blocked by the user");
    assert_eq!(blocked(), 1);
    say(&bot, 8801, "سلام").await;
    assert_eq!(blocked(), 0);
}

#[test]
fn only_a_gone_chat_marks_a_customer_blocked() {
    use crate::bot::telegram::gone_chat;
    for gone in [
        "Forbidden: bot was blocked by the user",
        "Bad Request: chat not found",
        "Forbidden: user is deactivated",
    ] {
        assert!(gone_chat(gone), "{}", gone);
    }
    for not in [
        "Too Many Requests: retry after 5",
        "error sending request for url",
    ] {
        assert!(!gone_chat(not), "{}", not);
    }
}

/// Every tap gets exactly one answer: empty at once, or the alert of what it asked for
#[tokio::test]
async fn a_tap_is_answered_once() {
    let (bot, log) = bot().await;
    let p = plan(&bot, "vip", 10.0, 100_000);
    let c = 7911;
    meet(&bot, c, "Sara");
    let o = order(&bot, c, p, "new", 0, "done");
    for (data, said) in [
        ("home".to_string(), ""),
        ("buy".into(), ""),
        ("zz:1".into(), ""),
        ("".into(), ""),
        (format!("tchk:{}", o), "این سفارش قبلاً پرداخت و فعال شده ✅"),
    ] {
        let qid = format!("q-{}", data);
        tap_id(&bot, c, &data, &qid).await;
        assert_eq!(answers(&log, &qid), [said], "{}", data);
    }
    assert!(bot.answered.lock().unwrap().is_empty());
    // a button of an earlier version's message leads to today's menu, for a customer and for the owner
    for (who, old, way) in [(c, "cat:3", "buy"), (ADMIN, "ag:o", "a:gift")] {
        tap(&bot, who, old).await;
        assert!(has(&log, who, way), "{}", old);
    }
}

/// A required channel: nothing opens before the customer is in it
#[tokio::test]
async fn the_required_channel_comes_first() {
    let router =
        axum::Router::new().route(
            "/:bot/:method",
            axum::routing::post(
                |axum::extract::Path((_b, m)): axum::extract::Path<(String, String)>,
                 body: String| async move {
                    let who: Value = serde_json::from_str(&body).unwrap_or_default();
                    let status = if who["user_id"] == 7921 {
                        "member"
                    } else {
                        "left"
                    };
                    axum::Json(if m == "getChatMember" {
                        json!({"ok": true, "result": {"status": status}})
                    } else {
                        json!({"ok": true, "result": {"message_id": 7}})
                    })
                },
            ),
        );
    let bot = bot_at(crate::test_app(), &serve(router).await, "T");
    bot.db().set("channel", "@kanki_ch");
    assert!(bot.joined(7921).await && !bot.joined(7922).await);
    assert!(!bot.mini_gate(7922).await);
}

/// «Too many requests» is waited for as long as Telegram asks; what cannot be reached is told without the bot's token
#[tokio::test]
async fn telegram_is_asked_again_and_the_token_never_shows() {
    let n = Arc::new(AtomicUsize::new(0));
    let n2 = n.clone();
    let busy = axum::Router::new().route("/:bot/:method", axum::routing::post(move || {
        let i = n2.fetch_add(1, SeqCst);
        async move {
            axum::Json(if i < 2 { json!({"ok": false, "error_code": 429, "description": "Too Many Requests: retry after 1", "parameters": {"retry_after": 1}}) } else { json!({"ok": true, "result": {"message_id": 7}}) })
        }
    }));
    let app = crate::test_app();
    let b = bot_at(app.clone(), &serve(busy).await, "SECRET123TOKEN");
    assert!(b.send(7, "hi", None).await.is_some());
    assert_eq!(n.load(SeqCst), 3);
    let away = bot_at(app, "http://127.0.0.1:1", "SECRET123TOKEN");
    let e = away
        .call_res("sendMessage", json!({"chat_id": 7, "text": "x"}))
        .await
        .unwrap_err();
    assert!(
        !e.contains("SECRET123TOKEN") && !e.contains("/bot"),
        "{}",
        e
    );
}

/// One customer tapping too fast is held after 20 taps in 10 seconds; an admin and a payment never
#[tokio::test]
async fn a_flood_is_held() {
    let (bot, _log) = bot().await;
    let held = |id: i64| {
        bot.flood(&json!({"callback_query": {"id": "f", "from": {"id": id}, "data": "home"}}))
            .is_some()
    };
    assert!((0..20).all(|_| !held(7601)));
    assert!(held(7601));
    assert!((0..30).all(|_| !held(ADMIN)));
    let paid = json!({"message": {"from": {"id": 7601}, "successful_payment": {}}});
    assert!(bot.flood(&paid).is_none());
}
