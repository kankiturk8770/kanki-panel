//! «🎁 هدیه و کد تخفیف»: put together by taps, given once to exactly those it is for, in the owner's own words
use super::*;

/// Taps of the owner one after the other (a word that is not a button is typed)
async fn owner(bot: &Bot, steps: &[&str]) {
    for s in steps {
        if s.contains(':') {
            tap(bot, ADMIN, s).await
        } else {
            say(bot, ADMIN, s).await
        }
    }
}

fn told(log: &Log, c: i64) -> usize {
    let l = log.lock().unwrap();
    let mine = l
        .iter()
        .filter(|(m, v)| m == "sendMessage" && v["chat_id"] == c);
    mine.filter(|(_, v)| v["text"].as_str().is_some_and(|t| t.contains("برای شما")))
        .count()
}

/// Three customers: one with two accounts in use, one with a trial, one whose account ended; and one who only wrote
fn people(bot: &Bot) -> [User; 4] {
    for (id, name) in [(701, "Ali"), (702, "Sara"), (703, "Reza"), (704, "Nima")] {
        meet(bot, id, name);
    }
    let [a, a2, t, over] = [(701, ""), (701, ""), (702, "trial"), (703, "")]
        .map(|(tg, notes)| account(bot, tg, "vip", notes));
    let db = bot.db();
    for (u, name) in [(&a, "ali"), (&a2, "ali2"), (&t, "sara"), (&over, "reza")] {
        db.exec("UPDATE users SET username=?1 WHERE id=?2", &[&name, &u.id])
            .unwrap();
    }
    db.exec(
        "UPDATE users SET expires_at=?1 WHERE id=?2",
        &[&(now() - 60), &over.id],
    )
    .unwrap();
    db.exec("UPDATE users SET limit_gb=0 WHERE id=?1", &[&a2.id])
        .unwrap();
    let p = plan(bot, "vip", 10.0, 100_000);
    order(bot, 703, p, "new", 0, "done");
    [a, a2, t, over]
}

/// A gift to everybody: every account in use once, each owner one message with the owner's words, whoever taps twice
#[tokio::test]
async fn a_gift_to_everybody_is_given_and_told_once() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let [a, a2, t, over] = people(&bot);
    let size = |u: &User| {
        let x = db.user(u.id).unwrap();
        (
            x.limit_gb - u.limit_gb,
            (x.expires_at - u.expires_at) / 86_400,
        )
    };
    owner(&bot, &["a:gift", "g:gift"]).await;
    // what is chosen can be seen
    let shown = |t: &str| buttons(&log, ADMIN).iter().any(|b| b.0 == t);
    assert!(shown("✅ همه") && shown("🛒 خریدارها"));
    owner(&bot, &["g:see"]).await;
    assert!(last(&log, ADMIN).contains("مقدار هدیه را انتخاب کنید"));
    owner(
        &bot,
        &[
            "g:page",
            "g:gb:5",
            "g:day:2",
            "g:note",
            "بابت قطعی دیروز <3",
            "g:see",
        ],
    )
    .await;
    let ask = plain(&last(&log, ADMIN));
    assert!(
        ask.contains("5 گیگ و 2 روز")
            && ask.contains("گیرنده: <b>2 اشتراک</b>")
            && ask.contains("بابت قطعی دیروز &lt;3"),
        "{}",
        ask
    );
    assert_eq!(told(&log, 701), 0, "nothing before the yes");
    owner(&bot, &["g:go", "g:go"]).await;
    // (an unlimited volume stays unlimited: it gets the days)
    assert_eq!((size(&a), size(&a2).1), ((5.0, 2), 2));
    assert_eq!(db.user(a2.id).unwrap().limit_gb, 0.0);
    assert_eq!(
        (size(&t), size(&over).0),
        ((0.0, 0), 0.0),
        "a trial or an ended account gets nothing"
    );
    let msg = last(&log, 701);
    assert!(
        msg.contains("بابت قطعی دیروز &lt;3") && msg.contains("5 گیگ و 2 روز"),
        "{}",
        msg
    );
    bot.tell_gifts().await;
    assert_eq!([701, 702, 703, 704].map(|c| told(&log, c)), [1, 0, 0, 0]);
    // what was given is not paid volume (an upgrade's credit does not count it)
    assert_eq!(
        db.count("SELECT CAST(gift_gb*10+gift_days AS INTEGER) FROM users WHERE id=1"),
        52
    );
}

/// A gift to one person, from their page: only that account, a trial too
#[tokio::test]
async fn a_gift_to_one_person() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let [a, _, t, _] = people(&bot);
    owner(&bot, &["a:search", "sara"]).await;
    tap(&bot, ADMIN, &format!("u:inf:{}", t.id)).await;
    owner(
        &bot,
        &[
            &format!("u:gft:{}", t.id),
            "g:own",
            "2.5 3",
            "g:see",
            "g:go",
        ],
    )
    .await;
    assert_eq!(db.user(t.id).unwrap().limit_gb, t.limit_gb + 2.5);
    assert_eq!(db.user(a.id).unwrap().limit_gb, a.limit_gb);
    assert_eq!([701, 702].map(|c| told(&log, c)), [0, 1]);
    // found by name from the section itself; a wrong amount is asked again
    owner(&bot, &["g:gift", "g:one", "ali"]).await;
    assert!(has(&log, ADMIN, &format!("g:pick:{}", a.id)));
    owner(&bot, &[&format!("g:pick:{}", a.id), "g:own", "5000"]).await;
    assert!(last(&log, ADMIN).contains("گیگ (0 تا 1000)"));
    owner(&bot, &["1", "g:see", "g:go"]).await;
    assert_eq!(db.user(a.id).unwrap().limit_gb, a.limit_gb + 1.0);
}

/// A code with every choice, sent where the owner says: the bot's people, those due, one person, the channel, nobody
#[tokio::test]
async fn a_code_goes_where_it_is_sent() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let [a, ..] = people(&bot);
    let row = |code: &str| -> (i64, i64, i64, String, String, i64) {
        db.with(|c| {
            c.query_row(
                "SELECT percent,uses_left,per_user,applies,tiers,tg FROM discounts WHERE code=?1",
                [code],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
        })
        .unwrap()
    };
    // to every person of the bot
    owner(
        &bot,
        &[
            "g:code",
            "g:name",
            "x",
            "yalda-30",
            "g:pct:30",
            "g:for:renew",
            "g:tier:vip",
            "g:uses:50",
            "g:valid:7",
            "g:once",
        ],
    )
    .await;
    owner(&bot, &["g:to:all", "g:note", "یلدا مبارک", "g:see"]).await;
    // (the four and the owner, who is a person of the bot too)
    assert!(plain(&last(&log, ADMIN)).contains("گیرنده: <b>5 نفر</b>"));
    owner(&bot, &["g:go"]).await;
    assert_eq!(
        row("YALDA-30"),
        (30, 50, 0, "renew".into(), "vip".into(), 0)
    );
    assert_eq!([701, 702, 703, 704].map(|c| told(&log, c)), [1; 4]);
    let t = plain(&last(&log, 704));
    for x in [
        "یلدا مبارک",
        "<code>YALDA-30</code>",
        "تخفیف: <b>30%</b>",
        "برای: <b>تمدید</b>",
        "سرویس: <b>Kanki VPN</b>",
        "اعتبار تا",
    ] {
        assert!(t.contains(x), "{}: {}", x, t);
    }
    assert!(has(&log, 704, "off:YALDA-30") && !has(&log, 704, "buy"));
    // the same name again: refused, nobody hears of it
    owner(&bot, &["g:code", "g:name", "YALDA-30", "g:to:all", "g:go"]).await;
    assert!(last(&log, ADMIN).contains("از قبل هست"));
    assert_eq!(told(&log, 704), 1);
    // to those whose renewal is due (here the account that just ended)
    owner(&bot, &["g:code", "g:name", "BACKNOW", "g:to:due", "g:go"]).await;
    assert_eq!([701, 702, 703, 704].map(|c| told(&log, c)), [1, 1, 2, 1]);
    // for one person: nobody else can use it
    owner(
        &bot,
        &[
            "g:code",
            "g:name",
            "ONLYALI",
            "g:one",
            "ali",
            &format!("g:pick:{}", a.id),
            "g:go",
        ],
    )
    .await;
    assert_eq!((row("ONLYALI").5, told(&log, 701)), (701, 2));
    let p = bot.plans(true)[0].0.id;
    let of = |who: i64| {
        bot.code_for(
            who,
            "ONLYALI",
            &Pending {
                plan: p,
                ..Default::default()
            },
        )
    };
    assert!(of(701).is_ok() && of(702).is_err());
    // to the channel: not without one, then one post with a way into the bot
    owner(
        &bot,
        &[
            "g:code",
            "g:name",
            "CHAN10",
            "g:pct:10",
            "g:to:channel",
            "g:see",
        ],
    )
    .await;
    assert!(last(&log, ADMIN).contains("کانال تنظیم نشده"));
    db.set("channel", "@kanki_ch");
    db.set("bot_username", "kanki_test_bot");
    owner(&bot, &["g:page", "g:see", "g:go"]).await;
    let post = log
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(_, v)| v["chat_id"] == "@kanki_ch")
        .unwrap()
        .1
        .clone();
    assert!(post["text"]
        .as_str()
        .unwrap()
        .contains("<code>CHAN10</code>"));
    assert_eq!(
        does(&post["reply_markup"]["inline_keyboard"][0][0]),
        "https://t.me/kanki_test_bot?start=off_CHAN10"
    );
    // only made; then the list: sent again from there, or deleted
    db.set("channel", "");
    owner(
        &bot,
        &[
            "g:code",
            "g:name",
            "QUIET",
            "g:to:nobody",
            "g:go",
            "g:codes",
        ],
    )
    .await;
    assert_eq!(told(&log, 704), 1);
    assert!(has(&log, ADMIN, "g:open:QUIET") && has(&log, ADMIN, "g:open:CHAN10"));
    owner(&bot, &["g:open:QUIET", "g:to:all", "g:go"]).await;
    assert_eq!(told(&log, 704), 2);
    owner(&bot, &["g:open:QUIET", "g:del:QUIET"]).await;
    assert!(!has(&log, ADMIN, "g:open:QUIET"));
    assert!(bot.code_for(701, "QUIET", &Pending::default()).is_err());
}

/// A restart between the giving and the telling: whoever was not told yet hears of it at the next round, the others not
/// again; a blocked bot is noted and stops nobody
#[tokio::test]
async fn the_messages_go_on_after_a_restart() {
    let (bot, log) = bot().await;
    let db = bot.db();
    people(&bot);
    owner(&bot, &["g:gift", "g:gb:1", "g:to:buyers", "g:see"]).await;
    // (the only buyer's account ended: nobody gets it)
    assert!(last(&log, ADMIN).contains("اشتراکی نیست"));
    db.immediate(|c| {
        c.execute(
            "INSERT INTO gifts(gb,days,code,note,at) VALUES(1,0,'','x',0)",
            [],
        )
        .map_err(sqlerr)?;
        c.execute(
            "INSERT INTO gift_to(gift,tg,told) VALUES(1,701,1),(1,702,0),(1,704,0)",
            [],
        )
        .map_err(sqlerr)
    })
    .unwrap();
    let again = bot_at(bot.app.clone(), &bot.api, "TEST");
    again.tell_gifts().await;
    again.tell_gifts().await;
    assert_eq!([701, 702, 704].map(|c| told(&log, c)), [0, 1, 1]);
}
