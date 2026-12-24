//! The customer from the first message on: the name, the trial, the friends, the reminders and the way back
use super::*;

/// From a Telegram name nobody can use to a bought account: a name is asked first, one trial a person, a finished trial
/// goes, and a purchase over a running trial keeps that account
#[tokio::test]
async fn the_way_of_a_customer() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let p = plan(&bot, "vip", 10.0, 100_000);
    let newcomer = |id: i64, name: &str| {
        bot.touch(
            id,
            &json!({"id": id, "first_name": name, "username": ""}),
            0,
        )
    };
    // A: only emoji and fancy letters: asked for a name, then the trial
    newcomer(100, "🌙✨ 𝓜𝓪𝓱");
    tap(&bot, 100, "trial").await;
    assert!(last(&log, 100).contains("✏️ <b>نام اشتراک</b>") && accounts(&bot, 100).is_empty());
    say(&bot, 100, "ma tab!").await;
    assert!(last(&log, 100).contains("این نام قبول نشد"));
    say(&bot, 100, "mahtab87").await;
    assert_eq!(
        accounts(&bot, 100),
        [(1, "mahtab87".into(), "trial".into())]
    );
    // B: asked too, with the English letters of the Telegram name as a one-tap answer; a taken name gets a number
    newcomer(200, "Mahtab87 ✨");
    tap(&bot, 200, "trial").await;
    assert!(accounts(&bot, 200).is_empty());
    let hint = ("⏭ نام تلگرام: mahtab87", "cfgsk:trial");
    assert!(buttons(&log, 200)
        .iter()
        .any(|b| (b.0.as_str(), b.1.as_str()) == hint));
    tap(&bot, 200, "cfgsk:trial").await;
    assert_eq!(
        accounts(&bot, 200),
        [(2, "mahtab872".into(), "trial".into())]
    );
    // one trial a person, also when it is over: it is deleted, its owner is told, and its number is free again
    let again = "قبلاً تست خود را گرفته‌اید";
    tap(&bot, 100, "trial").await;
    assert!(last(&log, 100).contains(again));
    db.exec("UPDATE users SET expires_at=?1 WHERE id=1", &[&(now() - 5)])
        .unwrap();
    bot.clean_trials().await;
    assert!(accounts(&bot, 100).is_empty() && last(&log, 100).contains("تست رایگان شما تمام شد"));
    tap(&bot, 100, "trial").await;
    assert!(last(&log, 100).contains(again));
    // C buys: the freed number (it has rested) and the name of their Telegram
    db.set("freed_numbers", "");
    newcomer(300, "Erfan");
    let o = order(&bot, 300, p, "new", 0, "approved");
    bot.fulfill(o).await;
    assert_eq!(
        accounts(&bot, 300),
        [(1, "erfan".into(), format!("order #{}", o))]
    );
    // B used the trial up but a receipt waits: the trial stays, and the approval makes that same account a bought one
    db.exec(
        "UPDATE users SET used_bytes=?1 WHERE id=2",
        &[&(20i64 << 30)],
    )
    .unwrap();
    let o = order(&bot, 200, p, "new", 0, "pending");
    bot.clean_trials().await;
    assert_eq!(accounts(&bot, 200).len(), 1);
    tap(&bot, ADMIN, &format!("ap:{}", o)).await;
    bot.clean_trials().await;
    assert_eq!(
        accounts(&bot, 200),
        [(2, "mahtab872".into(), format!("order #{}", o))]
    );
    // a buyer without a usable name is asked before the plans are shown
    newcomer(400, "علی");
    tap(&bot, 400, "buy").await;
    assert!(last(&log, 400).contains("✏️ <b>نام اشتراک</b>"));
    say(&bot, 400, "ali2").await;
    assert!(has(&log, 400, &format!("pl:{}:0", p)));
}

/// What the mini app asks for: the name checked as in the chat, and the trial once
#[tokio::test]
async fn the_mini_app_gives_a_name_and_the_trial_once() {
    let (bot, log) = bot().await;
    let c = 7101;
    assert!(bot.needs_name(c));
    for bad in ["1bad", "a", "sa ra", "سارا"] {
        assert!(bot.set_name(c, bad).is_err(), "{}", bad);
    }
    assert_eq!(bot.set_name(c, " Mahtab87 ").as_deref(), Ok("Mahtab87"));
    assert!(!bot.needs_name(c) && bot.trial_open(c));
    assert!(bot.trial(c, c, 0).await, "{}", last(&log, c));
    let a = accounts(&bot, c);
    assert_eq!((a.len(), a[0].1.to_lowercase().as_str()), (1, "mahtab87"));
    assert!(!bot.trial_open(c) && !bot.trial(c, c, 0).await);
    // switched off: nobody gets one
    bot.db().set("trial_on", "0");
    assert!(!bot.trial_open(7102) && !bot.trial(7102, 7102, 0).await);
}

/// Asked many times at once (the bot and the mini app) it gives one account
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_trial_asked_at_once_many_times_is_given_once() {
    let (bot, _log) = bot().await;
    let c = 7831;
    meet(&bot, c, "Kia");
    let mut tasks = vec![];
    for _ in 0..10 {
        let b = bot.clone();
        tasks.push(tokio::spawn(async move { b.trial(c, c, 0).await }));
    }
    let mut given = 0;
    for t in tasks {
        given += i32::from(t.await.unwrap());
    }
    assert_eq!((given, accounts(&bot, c).len()), (1, 1));
}

/// The trial: both services in one small account; its offer comes when the volume is gone or two hours in, once, and its
/// code works only for that customer
#[tokio::test]
async fn the_trial_and_its_offer() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let c = 7951;
    meet(&bot, c, "Sara");
    tap(&bot, c, "trial").await;
    let u = db.users_of_tg(c).remove(0);
    let size = (
        (u.limit_gb * 1024.0).round() as i64,
        u.max_conn,
        (u.expires_at - now() + 1800) / 3600,
    );
    assert_eq!(size, (500, 1, 2));
    assert!(u.combo_trial() && u.shows_v2() && u.shows_wg() && !u.shows_code());
    let t = last(&log, c);
    assert!(
        t.contains("500 مگابایت") && t.contains("2 ساعت") && t.contains("/sub/h/"),
        "{}",
        t
    );
    assert!(has(&log, c, &format!("amz:{}", u.id)));
    // not yet: an hour in, volume left
    bot.trial_hook().await;
    assert!(!last(&log, c).contains("TEST15"));
    db.exec(
        "UPDATE users SET created_at=?1 WHERE id=?2",
        &[&(now() - 7300), &u.id],
    )
    .unwrap();
    bot.trial_hook().await;
    let t = last(&log, c);
    assert!(
        t.contains("<code>TEST15</code>") && t.contains("12 ساعت"),
        "{}",
        t
    );
    let n = log.lock().unwrap().len();
    bot.trial_hook().await;
    assert_eq!(log.lock().unwrap().len(), n, "once");
    assert_eq!(bot.offer(c).0, 15);
    // the code is theirs alone, and the discount counts by itself on a new purchase
    let codes =
        [(c, "TEST15"), (7952, "TEST15"), (c, "BACK20")].map(|(w, x)| bot.personal_code(w, x));
    assert_eq!(codes, [Some(15), None, None]);
    let p = bot.plan(plan(&bot, "vip", 10.0, 100_000)).unwrap();
    assert_eq!(bot.price(c, &p, &Pending::default()).0, 85_000);
    assert_eq!(bot.price(c, &p, &Pending::renew(u.id)).0, 100_000);
    // the trial ends: it goes, and no second offer
    db.exec(
        "UPDATE users SET expires_at=?1 WHERE id=?2",
        &[&(now() - 5), &u.id],
    )
    .unwrap();
    let n = count(&log, "sendMessage", c);
    bot.clean_trials().await;
    assert_eq!(
        (accounts(&bot, c).len(), count(&log, "sendMessage", c)),
        (0, n)
    );
}

/// Keeping customers: one reminder a period (with extra volume when renewed now), the end, and five days later the
/// win-back code, which only that customer can use, once
#[tokio::test]
async fn the_reminder_the_renewal_gift_and_the_win_back() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let p = plan(&bot, "vip", 50.0, 110_000);
    let c = 7961;
    meet(&bot, c, "Ali");
    let u = account(&bot, c, "vip", "order #1");
    let ends = |at: i64| {
        db.exec("UPDATE users SET expires_at=?1 WHERE id=?2", &[&at, &u.id])
            .unwrap()
    };
    ends(now() + 40 * 3600);
    bot.retention(now()).await;
    let t = plain(&last(&log, c));
    assert!(
        t.contains("رو به پایان است") && t.contains("10% حجم") && t.contains("20 گیگ"),
        "{}",
        t
    );
    let n = log.lock().unwrap().len();
    bot.retention(now()).await;
    assert_eq!(log.lock().unwrap().len(), n, "once a period");
    // renewed now: 10% more volume; a second renewal has none
    for (o, gift) in [(1, true), (2, false)] {
        let id = order(&bot, c, p, "renew", u.id, "approved");
        let had = db.user(u.id).unwrap().limit_gb;
        bot.fulfill(id).await;
        let more = db.user(u.id).unwrap().limit_gb - had;
        assert_eq!(more, if gift { 55.0 } else { 50.0 }, "renewal {}", o);
        assert_eq!(
            last(&log, c).contains("هدیه‌ی تمدید به‌موقع: <b>5 گیگ</b>"),
            gift
        );
    }
    // the end, then five days later the code
    ends(now() - 60);
    bot.retention(now()).await;
    assert!(last(&log, c).contains("اشتراک شما تمام شد"));
    ends(now() - 5 * 86_400 - 60);
    bot.retention(now()).await;
    assert!(
        last(&log, c).contains("<code>BACK20</code>"),
        "{}",
        last(&log, c)
    );
    assert_eq!(
        [c, 7962].map(|w| bot.personal_code(w, "BACK20")),
        [Some(20), None]
    );
    // its button: the renewal with the code already on it; delivered with it, the code is used up
    tap(&bot, c, &format!("rbk:{}", u.id)).await;
    let pe = bot.pending(c);
    assert_eq!((pe.code.as_str(), pe.pct, pe.target), ("BACK20", 20, u.id));
    let o = by_card(&bot, c, p, u.id).await;
    assert_eq!(bot.order(o).unwrap().amount, 88_000);
    tap(&bot, ADMIN, &format!("ap:{}", o)).await;
    assert_eq!(bot.personal_code(c, "BACK20"), None);
    assert!(db.user(u.id).unwrap().active());
}

/// Invites: the friend pays less once, the inviter gets something on every purchase of the friend
#[tokio::test]
async fn an_invite_pays_both_sides() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let (host, friend) = (8201, 8202);
    meet(&bot, host, "Host");
    let mine = account(&bot, host, "vip", "order #1");
    let by = |id: i64| -> i64 {
        db.with(|c| {
            c.query_row("SELECT ref_by FROM bot_users WHERE tg_id=?1", [id], |r| {
                r.get(0)
            })
        })
        .unwrap()
    };
    // an unknown inviter or oneself is nobody's; a known one is
    say(&bot, 8203, "/start ref_999999").await;
    say(&bot, 8205, "/start ref_8205").await;
    assert_eq!((by(8203), by(8205)), (0, 0));
    say(&bot, friend, &format!("/start ref_{}", host)).await;
    assert_eq!(by(friend), host);
    assert!(last(&log, host).contains("با لینک شما آمد"));
    let p = bot.plan(plan(&bot, "vip", 30.0, 100_000)).unwrap();
    let price = |who: i64, pe: Pending| bot.price(who, &p, &pe).0;
    assert_eq!(price(friend, Pending::default()), 90_000);
    assert_eq!(price(friend, Pending::renew(1)), 100_000);
    assert_eq!(price(host, Pending::default()), 100_000);
    // the first purchase: 5 GB and 3 days of the settings, and 10% of its 30 GB; then only the 10%
    let had = db.user(mine.id).unwrap().limit_gb;
    db.set("ref_gb", "5");
    db.set("ref_days", "3");
    let got = || db.user(mine.id).unwrap().limit_gb - had;
    bot.fulfill(order(&bot, friend, p.id, "new", 0, "approved"))
        .await;
    assert_eq!(got(), 8.0);
    assert!(last(&log, host).contains("اولین خرید") && last(&log, host).contains("پاداش"));
    assert_eq!(
        price(friend, Pending::default()),
        100_000,
        "the first-purchase discount is used"
    );
    let theirs = db.users_of_tg(friend)[0].id;
    bot.fulfill(order(&bot, friend, p.id, "renew", theirs, "approved"))
        .await;
    assert_eq!(got(), 11.0);
    assert!(last(&log, host).contains("دوباره خرید کرد"));
    // the invite page; without the bot's name there is no broken link
    tap(&bot, host, "ref").await;
    assert!(!last(&log, host).contains("t.me/") && last(&log, host).contains("چند لحظه‌ی دیگر"));
    db.set("bot_username", "kanki_test_bot");
    tap(&bot, host, "ref").await;
    let (t, link) = (
        last(&log, host),
        format!("https://t.me/kanki_test_bot?start=ref_{}", host),
    );
    for x in [
        link.as_str(),
        "خریدار: <b>1</b>",
        "پاداش گرفته‌شده: <b>11 گیگ</b>",
    ] {
        assert!(t.contains(x), "{}: {}", x, t);
    }
    assert!(has(&log, host, &format!("copy:{}", link)));
    // the ready message says what the friend gets, and the link goes with it
    let share = buttons(&log, host)
        .into_iter()
        .find(|b| b.1.starts_with("https://t.me/share/url?"))
        .unwrap()
        .1;
    for x in ["10% تخفیف خرید اول", "تست رایگان", "Kanki VPN"] {
        assert!(share.contains(&url_enc(x)), "{}: {}", x, share);
    }
    assert!(share.contains(&format!("url={}", url_enc(&link))));
}

/// «بازگشت» never leaves a second page in the chat: from the invite page (its link is not a config), from a service's page
/// (its link is always there again); only a delivered message stays as it is
#[tokio::test]
async fn the_way_back_edits_the_page() {
    let (bot, log) = bot().await;
    let db = bot.db();
    db.set("bot_username", "kanki_test_bot");
    db.set("sub_base", "https://sub.example.com");
    let c = 7411;
    meet(&bot, c, "Sara");
    let u = account(&bot, c, "basic", "order #1");
    // a tap under a message with this text
    let under = |data: String, text: String| {
        let bot = bot.clone();
        async move {
            let q = json!({"id": "q", "from": person(&bot, c), "data": data,
                "message": {"message_id": 77, "chat": {"id": c, "type": "private"}, "text": text}});
            bot.on_callback(&q).await;
        }
    };
    let new = || count(&log, "sendMessage", c);
    tap(&bot, c, "ref").await;
    let (page, was) = (last(&log, c), new());
    assert!(page.contains("https://t.me/kanki_test_bot?start=ref_"));
    under("home".into(), page).await;
    assert_eq!(new(), was, "the invite page became the menu");
    tap(&bot, c, &format!("acc:{}", u.id)).await;
    let (page, was) = (last(&log, c), new());
    assert!(page.contains("/sub/h/") && has(&log, c, "back:my"));
    under("back:my".into(), page.clone()).await;
    assert_eq!(new(), was, "the service's page became the list");
    // the same link in a delivered message: a menu opens under it
    under("my".into(), page).await;
    assert_eq!(new(), was + 1);
}

/// The education center: a pinned tutorial stands on its device's page, the others in a list of their own; the login code's
/// page gives a customer only their own codes
#[tokio::test]
async fn the_education_center_has_every_tutorial_once() {
    let (bot, log) = bot().await;
    let db = bot.db();
    db.set("sub_base", "https://sub.example.com");
    db.set("app_link", "https://example.com/kanki.apk");
    let video = |id: i64, title: &str, pin: &[&str]| json!({"id": id, "title": title, "kind": "video", "file": "F", "caption": "", "for": pin});
    let (c, other) = (7421, 7422);
    meet(&bot, c, "Sara");
    meet(&bot, other, "Ali");
    tap(&bot, c, "guide").await;
    assert!(!has(&log, c, "ed:v"), "no list without a tutorial for it");
    bot.save_guides(&[
        video(1, "اندروید", &["v:a", "z:a"]),
        video(2, "ویندوز", &["v:w"]),
        video(3, "کانکی", &["k:a"]),
        video(4, "آپدیت", &["u:s"]),
        video(5, "معرفی", &[]),
    ]);
    tap(&bot, c, "guide").await;
    let main: Vec<String> = buttons(&log, c).into_iter().map(|b| b.1).collect();
    assert_eq!(
        main,
        ["app", "ed:a", "ed:i", "ed:d", "ed:u", "ed:v", "home"]
    );
    for (page, id) in [
        ("ed:a", 1),
        ("ed:d", 2),
        ("app", 3),
        ("ed:u", 4),
        ("ed:v", 5),
    ] {
        tap(&bot, c, page).await;
        let seen: Vec<String> = buttons(&log, c)
            .into_iter()
            .map(|b| b.1)
            .filter(|d| d.starts_with("gd:"))
            .collect();
        assert_eq!(seen, [format!("gd:{}", id)], "{}", page);
    }
    tap(&bot, c, "ed:d").await;
    assert!(has(&log, c, "https://sub.example.com/dl/app/hiddify-mac"));
    // the mini app's guide lists the same tutorials and has them sent to the chat, each as a new message
    let listed = bot.lessons();
    assert_eq!(listed.len(), 5);
    assert_eq!(listed[0]["for"], json!(["v:a", "z:a"]));
    assert!(listed[0]["file"].is_null(), "a file's id stays in the bot");
    let videos = count(&log, "sendVideo", c);
    assert_eq!(bot.send_lesson(c, "gd", "2").await, Some(true));
    assert_eq!(count(&log, "sendVideo", c), videos + 1);
    assert_eq!(bot.send_lesson(c, "ed", "i").await, Some(true));
    assert!(plain(&last(&log, c)).contains("آیفون"));
    assert_eq!(bot.send_lesson(c, "app", "a").await, Some(true));
    for (kind, which) in [("gd", "9"), ("gd", "x"), ("ed", "k"), ("cfg", "w")] {
        assert_eq!(bot.send_lesson(c, kind, which).await, None);
    }
    // the code: one's own only
    let (mine, theirs) = (
        account(&bot, c, "vip", "order #1"),
        account(&bot, other, "vip", "order #2"),
    );
    tap(&bot, c, "ed:k").await;
    assert!(has(&log, c, &format!("copy:{}", mine.sub_code())));
    assert!(!has(&log, c, &format!("copy:{}", theirs.sub_code())));
}

/// No reward for inviting oneself or in a loop; an inviter without an account keeps the reward for later
#[tokio::test]
async fn referrals_never_loop_and_wait_for_an_account() {
    let (bot, _log) = bot().await;
    let db = bot.db();
    db.set("ref_gb", "5");
    db.set("ref_days", "3");
    let (a, z) = (7851, 7852);
    meet(&bot, a, "Aa");
    bot.touch(z, &json!({"id": z, "first_name": "Zz"}), a);
    let cfg = RefCfg::read(db);
    let reward = |who: i64| {
        db.immediate(|c| referral_tx(c, who, 20.0, &cfg))
            .unwrap()
            .is_some()
    };
    db.exec("UPDATE bot_users SET ref_by=?1 WHERE tg_id=?2", &[&z, &a])
        .unwrap();
    assert!(!reward(z) && !reward(a), "each invited the other");
    db.exec("UPDATE bot_users SET ref_by=tg_id WHERE tg_id=?1", &[&a])
        .unwrap();
    assert!(!reward(a), "oneself");
    // a real one: kept in the bank (5 GB and 3 days, and 10% of 20 GB), and it goes to the inviter's first account
    db.exec("UPDATE bot_users SET ref_by=0 WHERE tg_id=?1", &[&a])
        .unwrap();
    assert!(reward(z));
    let p = plan(&bot, "vip", 10.0, 100_000);
    bot.fulfill(order(&bot, a, p, "new", 0, "approved")).await;
    let u = db.users_of_tg(a).remove(0);
    assert_eq!(u.limit_gb, 17.0);
    assert!(u.expires_at > now() + 32 * 86_400);
    let left = db.count("SELECT COUNT(*) FROM bot_users WHERE ref_bank_gb>0 OR ref_bank_days>0");
    assert_eq!(left, 0, "taken once");
}

/// Every page of a customer: with an account of each tier, a trial taken and nothing to buy with, nothing is a dead end
#[tokio::test]
async fn every_page_of_a_customer_opens() {
    let (bot, log) = bot().await;
    let db = bot.db();
    crate::shop::curated_once(db);
    db.set("support", "@kanki_support");
    db.set("app_link", "https://example.com/kanki.apk");
    db.set("win_link", "https://example.com/KankiVPN-Setup.exe");
    let info = r#"{"awg_pub":"YXdncHViYXdncHViYXdncHViYXdncHViYXdncHViYXc=","awg_port":"51821","wg_pub":"YXdncHViYXdncHViYXdncHViYXdncHViYXdncHViYXc=","wg_port":"51820","hy2_port":"8443"}"#;
    db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online) VALUES('de','DE','https://x','198.51.100.8','t','custom',?1,1)", &[&info]).unwrap();
    let c = 7401;
    meet(&bot, c, "Sara");
    for tier in ["basic", "pro", "vip"] {
        account(&bot, c, tier, "order #1");
    }
    tap(&bot, c, "home").await;
    let seen = walk(&bot, &log, c, "home", &[]).await;
    for d in [
        "buy", "trial", "my", "guide", "app", "ed:a", "ed:i", "ed:d", "ed:u", "ed:k", "ref",
        "support", "disc", "pay:card",
    ] {
        assert!(
            seen.iter().any(|x| x == d),
            "{} was not reached: {:?}",
            d,
            seen
        );
    }
    assert!(!seen.iter().any(|x| x == "adm" || x.starts_with("a:")));
    // an admin's buttons do nothing for a customer, whatever they carry
    let n = log.lock().unwrap().len();
    for d in [
        "adm",
        "a:set",
        "tg:sales_on",
        "set:support",
        "u:dly:1",
        "p:dely:1",
        "g:go",
        "ap:1",
        "say:send",
    ] {
        tap(&bot, c, d).await;
    }
    say(&bot, c, "x").await;
    let after = log.lock().unwrap()[n..].to_vec();
    assert!(after
        .iter()
        .all(|(m, v)| m == "answerCallbackQuery" || v["chat_id"] == c));
    assert!(db.on("sales_on") && db.user(1).is_some());
}
