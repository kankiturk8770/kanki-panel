//! «🔄 اشتراک را به‌روز کنید»: each customer gets the part of their own service, once, also over a restart
use super::*;

/// Three customers with one service each, one with two accounts, one whose account is over, one who left the bot
fn customers(bot: &Bot) -> [i64; 6] {
    let ids = [7601, 7602, 7603, 7604, 7605, 7606];
    for (c, name) in ids
        .into_iter()
        .zip(["Ali", "Bea", "Cam", "Dor", "Eva", "Fay"])
    {
        meet(bot, c, name);
    }
    account(bot, ids[0], "vip", "order #1");
    account(bot, ids[1], "basic", "order #2");
    account(bot, ids[2], "pro", "order #3");
    account(bot, ids[3], "pro", "order #4");
    account(bot, ids[3], "basic", "order #5");
    let over = account(bot, ids[4], "vip", "order #6");
    bot.db()
        .exec("UPDATE users SET expires_at=1 WHERE id=?1", &[&over.id])
        .unwrap();
    account(bot, ids[5], "vip", "order #7");
    bot.db()
        .exec("UPDATE bot_users SET blocked=1 WHERE tg_id=?1", &[&ids[5]])
        .unwrap();
    ids
}

const APP: &str = "اشتراک من";
const V2: &str = "Update subscription";
const FILES: &str = "دریافت فایل‌های تازه";

#[tokio::test]
async fn each_customer_gets_their_own_part_once() {
    let (bot, log) = bot().await;
    server(&bot);
    let [ali, bea, cam, dor, eva, fay] = customers(&bot);
    tap(&bot, ADMIN, "a:say").await;
    assert!(has(&log, ADMIN, "a:upd"));
    tap(&bot, ADMIN, "a:upd").await;
    assert!(last(&log, ADMIN).contains("گیرنده: <b>4 نفر"));
    tap(&bot, ADMIN, "upd:note").await;
    say(&bot, ADMIN, "سرورها <قوی‌تر> شدند & امن‌تر").await;
    assert!(last(&log, ADMIN).contains("سرورها &lt;قوی‌تر&gt; شدند &amp; امن‌تر"));
    // the preview is the owner's alone: one message a service, its buttons give nobody's files, nothing is sent yet
    tap(&bot, ADMIN, "upd:see").await;
    assert!(has(&log, ADMIN, "upd:go:1"));
    tap(&bot, ADMIN, "upx:1").await;
    assert_eq!(count(&log, "sendMessage", ali), 0);
    // sent; tapped again it is not sent again
    tokio::join!(
        tap(&bot, ADMIN, "upd:go:1"),
        tap(&bot, ADMIN, "upd:go:1"),
        bot.tell_notices()
    );
    tap(&bot, ADMIN, "upd:go:1").await;
    assert!(last(&log, ADMIN).contains("قبلاً فرستاده شده"));
    for (c, parts) in [
        (ali, [true, false, false]),
        (bea, [false, true, false]),
        (cam, [false, false, true]),
        (dor, [false, true, true]),
    ] {
        assert_eq!(count(&log, "sendMessage", c), 1, "{}", c);
        let t = last(&log, c);
        assert_eq!(
            [APP, V2, FILES].map(|x| t.contains(x)),
            parts,
            "{}: {}",
            c,
            t
        );
        assert!(t.contains("&lt;قوی‌تر&gt;"));
    }
    assert_eq!([eva, fay].map(|c| count(&log, "sendMessage", c)), [0, 0]);
    // the buttons are of their own accounts, and the files' one works
    let id = |c: i64, i: usize| accounts(&bot, c)[i].0;
    assert!(has(&log, cam, &format!("amz:{}", id(cam, 0))));
    let named: Vec<String> = buttons(&log, dor).into_iter().map(|b| b.0).collect();
    for u in bot.db().users_of_tg(dor) {
        assert!(
            named.iter().any(|t| t.ends_with(&u.username)),
            "{:?}",
            named
        );
    }
    tap(&bot, cam, &format!("amz:{}", id(cam, 0))).await;
    assert!(last(&log, cam).contains("AmneziaVPN"));
    // the next one starts empty and may leave services out
    assert_eq!(bot.db().get("upd_note"), "");
    for d in ["upd:t:vip", "upd:t:pro", "upd:see"] {
        tap(&bot, ADMIN, d).await;
    }
    assert!(last(&log, ADMIN).contains("گیرنده: <b>2 نفر"));
    tap(&bot, ADMIN, "upd:go:2").await;
    let t = last(&log, dor);
    assert!(t.contains(V2) && !t.contains(FILES) && t.contains("سرورها تازه شدند"));
    assert_eq!(count(&log, "sendMessage", ali), 1);
}

/// Stopped in the middle, the rest is told after the restart and nobody twice; the owner hears how it went, once
#[tokio::test]
async fn a_restart_loses_and_repeats_nobody() {
    let (bot, log) = bot().await;
    server(&bot);
    let [ali, bea, cam, dor, ..] = customers(&bot);
    bot.db()
        .with(|c| {
            c.execute_batch(&format!(
                "INSERT INTO notices(id,note,skip,at) VALUES(1,'سلام','',{});
                 INSERT INTO notice_to(notice,tg,told) VALUES(1,{},1),(1,{},0),(1,{},2),(1,{},0);",
                now(),
                ali,
                bea,
                cam,
                dor
            ))
        })
        .unwrap();
    // one whose account ended meanwhile is not told of it
    bot.db()
        .exec("UPDATE users SET enabled=0 WHERE tg_id=?1", &[&dor])
        .unwrap();
    let again = bot_at(bot.app.clone(), &bot.api, "TEST");
    again.tell_notices().await;
    again.tell_notices().await;
    assert_eq!(
        [ali, bea, cam, dor].map(|c| count(&log, "sendMessage", c)),
        [0, 1, 0, 0]
    );
    let t = last(&log, ADMIN);
    assert!(
        t.contains("رسید به: <b>2 نفر") && t.contains("نرسید به: <b>1 نفر"),
        "{}",
        t
    );
    assert_eq!(count(&log, "sendMessage", ADMIN), 1);
}

/// A customer cannot open the page, change the words or send it
#[tokio::test]
async fn only_the_owner_sends_it() {
    let (bot, log) = bot().await;
    server(&bot);
    let [ali, bea, ..] = customers(&bot);
    for d in [
        "a:upd",
        "upd:note",
        "upd:t:vip",
        "upd:see",
        "upd:go:1",
        "upx:1",
    ] {
        tap(&bot, ali, d).await;
    }
    say(&bot, ali, "متن من").await;
    let n = bot
        .db()
        .rows("SELECT COUNT(*) FROM notices", [], |r| r.get::<_, i64>(0));
    assert_eq!(n.unwrap(), [0]);
    assert_eq!(
        (bot.db().get("upd_note"), bot.db().get("upd_skip")),
        Default::default()
    );
    assert_eq!(count(&log, "sendMessage", bea), 0);
    // too long is refused, not cut
    tap(&bot, ADMIN, "upd:note").await;
    say(&bot, ADMIN, &"ن".repeat(1501)).await;
    assert!(last(&log, ADMIN).contains("1501") && bot.db().get("upd_note").is_empty());
    say(&bot, ADMIN, "کوتاه").await;
    assert_eq!(bot.db().get("upd_note"), "کوتاه");
}

/// Servers that changed by themselves: the owner hears it once, with the message for the Amnezia and app customers ready
#[tokio::test]
async fn the_owner_hears_of_the_new_amnezia() {
    let (bot, log) = bot().await;
    server(&bot);
    let [_, bea, ..] = customers(&bot);
    let old = now() - 3600;
    let news = ["DE <1>", "FR"].map(|n| (n.to_string(), old));
    bot.db().save_json("awg_news", &news.to_vec());
    bot.tell_awg_news().await;
    bot.tell_awg_news().await;
    assert_eq!(count(&log, "sendMessage", ADMIN), 1);
    let t = last(&log, ADMIN);
    assert!(t.contains("DE &lt;1&gt;") && t.contains("FR"), "{}", t);
    tap(&bot, ADMIN, "upd:awg").await;
    assert!(last(&log, ADMIN).contains("گیرنده: <b>3 نفر"));
    tap(&bot, ADMIN, "upd:see").await;
    tap(&bot, ADMIN, "upd:go:1").await;
    assert_eq!(count(&log, "sendMessage", bea), 0);
}
