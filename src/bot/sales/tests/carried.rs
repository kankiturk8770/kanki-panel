//! A code that comes with a button (`carried.rs`): the channel's link brings it in, it counts only for what it is for, and a
//! link gives nothing the code itself does not
use super::*;

/// A code of the owner: its percent, its uses (0 = no end), once a person, for what, for which tiers, until when
fn code(bot: &Bot, name: &str, uses: i64, applies: &str, tiers: &str, until: i64) {
    bot.db()
        .exec(
            "INSERT INTO discounts(code,percent,uses_left,expires,per_user,applies,tiers) VALUES(?1,20,?2,?3,1,?4,?5)",
            &[&name, &uses, &until, &applies, &tiers],
        )
        .unwrap();
}

/// From the channel's button to the order: the app's plans cost 20 % less, the others what they always cost, and used once
/// it is over
#[tokio::test]
async fn the_channels_button_brings_the_discount() {
    let (bot, log) = bot().await;
    server(&bot);
    let (vip, basic) = (
        plan(&bot, "vip", 30.0, 100_000),
        plan(&bot, "basic", 30.0, 80_000),
    );
    code(&bot, "KANKI20", -1, "all", "vip", 0);
    let c = 8300;
    meet(&bot, c, "Sam");
    say(&bot, c, "/start off_KANKI20").await;
    let t = plain(&last(&log, c));
    assert!(t.contains("20%") && t.contains("Kanki VPN"), "{}", t);
    // only the plans it is for are shown first; the others keep their price
    tap(&bot, c, &format!("pl:{}:0", vip)).await;
    let pe = bot.pending(c);
    assert_eq!((pe.code.as_str(), pe.pct), ("KANKI20", 20));
    assert_eq!(bot.price(c, &bot.plan(vip).unwrap(), &pe).0, 80_000);
    tap(&bot, c, &format!("pl:{}:0", basic)).await;
    let pe = bot.pending(c);
    assert_eq!((pe.code.as_str(), pe.pct), ("", 0));
    assert_eq!(bot.price(c, &bot.plan(basic).unwrap(), &pe).0, 80_000);
    // bought with it; then it is used up for this person
    let o = by_card(&bot, c, vip, 0).await;
    assert_eq!(bot.order(o).unwrap().amount, 80_000);
    tap(&bot, ADMIN, &format!("ap:{}", o)).await;
    tap(&bot, c, &format!("pl:{}:0", vip)).await;
    assert_eq!(bot.pending(c).code, "");
    say(&bot, c, "/start off_KANKI20").await;
    assert!(last(&log, c).contains("این تخفیف الان باز نیست"));
}

/// Unknown, over, used up, for others: the link says so and gives nothing; tried again and again it is not looked up at all
#[tokio::test]
async fn a_link_gives_only_what_its_code_does() {
    let (bot, log) = bot().await;
    server(&bot);
    let vip = plan(&bot, "vip", 30.0, 100_000);
    code(&bot, "OVER20", -1, "all", "", now() - 5);
    code(&bot, "EMPTY20", 0, "all", "", 0);
    code(&bot, "PRO20", -1, "all", "pro", 0);
    code(&bot, "OTHER20", -1, "all", "", 0);
    bot.db()
        .exec("UPDATE discounts SET tg=1 WHERE code='OTHER20'", &[])
        .unwrap();
    let c = 8310;
    meet(&bot, c, "Kim");
    for w in ["OVER20", "EMPTY20", "PRO20", "OTHER20", "NOSUCH"] {
        say(&bot, c, &format!("/start off_{}", w)).await;
        assert!(last(&log, c).contains("این تخفیف الان باز نیست"), "{}", w);
        tap(&bot, c, &format!("pl:{}:0", vip)).await;
        assert_eq!(bot.pending(c).code, "", "{}", w);
    }
    // what is no code at all is a plain start
    for w in ["off_", "off_x' OR 1=1", "off_%3Cb%3E"] {
        say(&bot, c, &format!("/start {}", w)).await;
        assert!(!last(&log, c).contains("OR 1=1") && !last(&log, c).contains("<b>&"));
    }
    code(&bot, "REAL20", -1, "all", "", 0);
    for i in 0..30 {
        say(&bot, c, &format!("/start off_GUESS{}", i)).await;
    }
    say(&bot, c, "/start off_REAL20").await;
    assert!(last(&log, c).contains("لینک تخفیف زیاد باز شد"));
    assert_eq!(bot.came_code(c), "");
}

/// It ends between the link and the order: the price without it, never an order at the old one
#[tokio::test]
async fn a_code_that_ended_on_the_way_gives_nothing() {
    let (bot, _log) = bot().await;
    server(&bot);
    let vip = plan(&bot, "vip", 30.0, 100_000);
    code(&bot, "SOON20", -1, "all", "vip", now() + 3600);
    let c = 8320;
    meet(&bot, c, "Lena");
    say(&bot, c, "/start off_SOON20").await;
    bot.db()
        .exec("UPDATE discounts SET expires=?1", &[&(now() - 1)])
        .unwrap();
    let o = by_card(&bot, c, vip, 0).await;
    assert_eq!(bot.order(o).unwrap().amount, 100_000);
}

/// Somebody new: the name is asked, and the plans with the discount come right after it; the code survives a restart
#[tokio::test]
async fn a_newcomer_keeps_the_discount() {
    let (bot, log) = bot().await;
    server(&bot);
    let vip = plan(&bot, "vip", 30.0, 100_000);
    code(&bot, "HELLO20", -1, "new", "vip", 0);
    let c = 8330;
    bot.touch(c, &json!({"id": c, "first_name": "🌙", "username": ""}), 0);
    say(&bot, c, "/start off_HELLO20").await;
    assert!(last(&log, c).contains("✏️ <b>نام اشتراک</b>"));
    let again = bot_at(bot.app.clone(), &bot.api, "TEST");
    say(&again, c, "/start").await;
    say(&bot, c, "newone").await;
    assert!(has(&log, c, &format!("pl:{}:0", vip)), "{}", last(&log, c));
    tap(&again, c, &format!("pl:{}:0", vip)).await;
    assert_eq!(again.pending(c).pct, 20);
    // only for a first purchase: a renewal is what it was
    let u = account(&bot, c, "vip", "order #1");
    tap(&bot, c, &format!("pl:{}:{}", vip, u.id)).await;
    assert_eq!(bot.pending(c).pct, 0);
}

/// The owner makes the code and its glass button in one go: the post of the channel opens the bot with it
#[tokio::test]
async fn the_owner_posts_the_button() {
    let (bot, log) = bot().await;
    let db = bot.db();
    server(&bot);
    plan(&bot, "vip", 30.0, 100_000);
    db.set("channel", "@kanki_ch");
    db.set("bot_username", "kanki_test_bot");
    for d in ["g:post", "g:name"] {
        tap(&bot, ADMIN, d).await;
    }
    say(&bot, ADMIN, "summer20").await;
    for d in ["g:pct:20", "g:see", "g:go"] {
        tap(&bot, ADMIN, d).await;
    }
    let post = last_msg_to(&log, "@kanki_ch");
    let t = plain(post["text"].as_str().unwrap());
    assert!(t.contains("20%") && t.contains("Kanki VPN"), "{}", t);
    assert_eq!(
        does(&post["reply_markup"]["inline_keyboard"][0][0]),
        "https://t.me/kanki_test_bot?start=off_SUMMER20"
    );
    // who is not in the channel joins first, and the button under that goes on with the code
    say(&bot, 8340, "/start off_SUMMER20").await;
    assert!(has(&log, 8340, "off:SUMMER20"));
}

/// The last message to a chat that has a name (a channel)
fn last_msg_to(log: &Log, chat: &str) -> Value {
    let l = log.lock().unwrap();
    let found = l.iter().rev().find(|(_, v)| v["chat_id"] == chat);
    found.expect("a post").1.clone()
}
