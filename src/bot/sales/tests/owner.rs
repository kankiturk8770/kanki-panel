//! The owner's side in the chat: every page opens, settings and plans are checked before they are kept, an account is
//! managed whole, and what was changed stands in the audit
use super::*;

/// Every button of the owner's pages leads somewhere, with an account, a plan, an order, a tutorial and a code to open
#[tokio::test]
async fn every_page_of_the_owner_opens() {
    let (bot, log) = bot().await;
    let db = bot.db();
    crate::shop::curated_once(db);
    prices(&bot);
    meet(&bot, 7001, "Sara");
    let u = account(&bot, 7001, "vip", "order #1");
    let p = bot.plans(true)[0].0.id;
    order(&bot, 7001, p, "new", 0, "error");
    order(&bot, 7001, p, "new", 0, "waiting");
    bot.save_guides(&[
        json!({"id": 1, "title": "Kanki", "kind": "text", "file": "", "caption": "x"}),
    ]);
    db.exec(
        "INSERT INTO discounts(code,percent,uses_left) VALUES('OFF20',20,5)",
        &[],
    )
    .unwrap();
    // (what deletes or decides is tried on its own, not on the way)
    let skip = [
        "ap:", "rj:", "p:dely", "p:stdy", "v:dely", "g:del", "bsc:", "tg:", "hd:", "rs:",
    ];
    let mut seen = walk(&bot, &log, ADMIN, "adm", &skip).await;
    seen.extend(
        walk(
            &bot,
            &log,
            ADMIN,
            &format!("u:inf:{}", u.id),
            &["u:dly", "a:", "adm", "g:"],
        )
        .await,
    );
    let reached = |d: &str| seen.iter().any(|x| x.starts_with(d));
    for d in [
        "a:gift",
        "a:orders",
        "a:stats",
        "a:search",
        "a:make",
        "a:plans",
        "a:pay",
        "a:say",
        "a:guides",
        "a:looks",
        "a:set",
        "a:trial",
        "a:ref",
        "a:apps",
        "a:price",
        "a:btns",
        "a:txts",
        "g:gift",
        "g:code",
        "g:codes",
        "g:open:",
        "g:one",
        "p:see:",
        "p:f:",
        "p:new",
        "p:price:svc:",
        "p:price:set:",
        "v:see:",
        "v:pin:",
        "v:new",
        "bv:",
        "bic:",
        "tv:",
        "set:btn_",
        "set:welcome",
        "set:card_number",
        "set:toncenter_key",
        "f:new",
        "say:send",
        "say:pin",
        "u:gft:",
        "u:ext:",
        "u:ren:",
        "u:rst:",
        "u:tgl:",
        "u:rgn:",
        "u:del:",
    ] {
        assert!(reached(d), "{} was not reached", d);
    }
    // the bot only sells: no backup, no server or tunnel of the panel on any page
    let l = log.lock().unwrap();
    assert!(!l.iter().any(|(_, v)| v["text"]
        .as_str()
        .is_some_and(|t| t.contains("بکاپ پنل") || t.contains("تانل"))));
}

/// What is typed for a setting is checked and kept as the panel keeps it; a made-up button never reaches a setting of the
/// panel; a secret is not written in the chat again
#[tokio::test]
async fn a_setting_is_checked_before_it_is_kept() {
    let (bot, log) = bot().await;
    let db = bot.db();
    db.set("totp_on", "1");
    db.set("ip_allow", "10.0.0.0/8");
    for (k, text, kept) in [
        ("ref_pct", "۱۰.0", "10"),
        ("ref_pct", "1e9", "10"),
        ("support", "@help", "@help"),
        ("trial_mb", "250", "250"),
        (
            "ton_address",
            "UQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqEBJ",
            "",
        ),
        (
            "ton_address",
            "UQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqEBI",
            "UQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqEBI",
        ),
        ("btn_buy", "🛒 بخر", "🛒 بخر"),
        ("txt_bought", "✅ <b>مبارک", ""),
    ] {
        tap(&bot, ADMIN, &format!("set:{}", k)).await;
        say(&bot, ADMIN, text).await;
        if k != "txt_bought" {
            assert_eq!(db.get(k), kept, "{} = {}", k, text);
        }
    }
    for (d, text) in [
        ("set:api_key", "attackerchosenkey0123456789"),
        ("set:bot_token", "1:evil"),
        ("tg:totp_on", ""),
        ("rs:ip_allow", ""),
        ("hd:bot_token", ""),
    ] {
        tap(&bot, ADMIN, d).await;
        say(&bot, ADMIN, text).await;
    }
    assert_eq!(
        ["totp_on", "ip_allow", "api_key"].map(|k| db.get(k)),
        ["1", "10.0.0.0/8", ""]
    );
    assert!(db.get("bot_token") != "1:evil" && db.stored("hide_bot_token") == Ok(None));
    // on and off, and the pages that show it
    for (d, k) in [
        ("tg:sales_on", "sales_on"),
        ("tg:trial_on", "trial_on"),
        ("hd:trial", "hide_trial"),
    ] {
        let was = db.on(k);
        tap(&bot, ADMIN, d).await;
        assert_ne!(db.on(k), was, "{}", d);
    }
    // a switch says how it stands
    for (on, dot) in [("1", "🟢"), ("0", "⚪️")] {
        db.set("card_on", on);
        tap(&bot, ADMIN, "a:pay").await;
        let want = format!("{} کارت به کارت", dot);
        assert!(
            buttons(&log, ADMIN).iter().any(|b| b.0 == want),
            "{:?}",
            buttons(&log, ADMIN)
        );
    }
    db.set("toncenter_key", "abcdef0123456789secret");
    tap(&bot, ADMIN, "set:toncenter_key").await;
    let t = last(&log, ADMIN);
    assert!(t.contains("…cret") && !t.contains("abcdef"), "{}", t);
    // a customer's typed answer is never a setting
    bot.ask(7001, Wait::Set("support".into()));
    say(&bot, 7001, "@evil").await;
    assert_eq!(db.get("support"), "@help");
}

/// A plan from «new» to the shop and out of it: off until it has a price, every field typed, its orders stay when it goes
#[tokio::test]
async fn a_plan_is_made_sold_and_deleted() {
    let (bot, log) = bot().await;
    tap(&bot, ADMIN, "p:new").await;
    let id = bot.db().count("SELECT MAX(id) FROM plans");
    tap(&bot, ADMIN, &format!("p:on:{}", id)).await;
    assert!(bot.plan_on_sale(id).is_none(), "no price yet");
    for (f, text) in [
        ("toman", "120,000"),
        ("gb", "40"),
        ("days", "60"),
        ("conns", "2"),
        ("name", "ویژه"),
        ("badge", "🔥 داغ"),
        ("old_toman", "150000"),
    ] {
        tap(&bot, ADMIN, &format!("p:f:{}:{}", id, f)).await;
        say(&bot, ADMIN, text).await;
    }
    tap(&bot, ADMIN, &format!("p:f:{}:days", id)).await;
    say(&bot, ADMIN, "-3").await;
    assert!(last(&log, ADMIN).contains("مقدار نادرست"));
    // its tier goes round: VIP, V2Ray, Amnezia
    for want in ["basic", "pro", "vip", "basic"] {
        tap(&bot, ADMIN, &format!("p:tier:{}", id)).await;
        assert_eq!(bot.plan(id).unwrap().service, want);
    }
    tap(&bot, ADMIN, &format!("p:on:{}", id)).await;
    let p = bot.plan_on_sale(id).unwrap();
    assert_eq!(
        (p.toman, p.gb, p.days, p.conns, p.old_toman, p.name.as_str()),
        (120_000, 40.0, 60, 2, 150_000, "ویژه")
    );
    // a purchase that waits, then the plan is deleted: gone from the shop, the purchase is still delivered
    let c = 7001;
    meet(&bot, c, "Sara");
    let o = by_card(&bot, c, id, 0).await;
    tap(&bot, ADMIN, &format!("p:dely:{}", id)).await;
    assert!(bot.plan_on_sale(id).is_none() && !has(&log, ADMIN, &format!("p:see:{}", id)));
    tap(&bot, ADMIN, &format!("ap:{}", o)).await;
    assert_eq!(bot.db().users_of_tg(c)[0].limit_gb, 40.0);
    // the row of a customer's own plan is not the owner's: not listed, not changed
    let own = crate::shop::custom_plan(bot.db(), "vip", 25, 30, 1).unwrap();
    for d in [
        "a:plans".to_string(),
        format!("p:on:{}", own),
        format!("p:tier:{}", own),
    ] {
        tap(&bot, ADMIN, &d).await;
        assert!(!has(&log, ADMIN, &format!("p:see:{}", own)));
    }
    assert_eq!(
        bot.db()
            .count(&format!("SELECT active FROM plans WHERE id={}", own)),
        2
    );
    // the standard list back
    tap(&bot, ADMIN, "p:std").await;
    tap(&bot, ADMIN, "p:stdy").await;
    assert_eq!(bot.plans(true).len(), crate::shop::CURATED.len());
}

/// The price list of custom plans: a value typed changes the price in the shop, a wrong one changes nothing
#[tokio::test]
async fn the_price_list_is_changed_in_the_chat() {
    let (bot, log) = bot().await;
    let price = || crate::shop::pricing(bot.db()).price("vip", 50.0, 30, 1, true);
    let was = price();
    tap(&bot, ADMIN, "p:price:set:vip.base").await;
    say(&bot, ADMIN, "x").await;
    assert!(last(&log, ADMIN).contains("مقدار نادرست") && price() == was);
    say(&bot, ADMIN, "80000").await;
    assert!(price() > was && last(&log, ADMIN).contains("پلن دلخواه"));
}

/// An account from the chat: made, found, extended, renamed, stopped, given new keys, deleted; and all of it in the audit
/// under the owner's Telegram number, without a value
#[tokio::test]
async fn an_account_is_managed_whole_and_audited() {
    let (bot, log) = bot().await;
    let db = bot.db();
    tap(&bot, ADMIN, "a:make").await;
    say(&bot, ADMIN, "50 x 2").await;
    assert!(last(&log, ADMIN).contains("روز 0 تا 36500"));
    say(&bot, ADMIN, "50 30 2 ali").await;
    let u = db.users().remove(0);
    assert_eq!(
        (u.username.as_str(), u.limit_gb, u.max_conn),
        ("ali", 50.0, 2)
    );
    meet(&bot, 7001, "Sara");
    let other = account(&bot, 7001, "vip", "");
    let act = |x: &str| format!("u:{}:{}", x, u.id);
    tap(&bot, ADMIN, "a:search").await;
    say(&bot, ADMIN, "nobody").await;
    assert!(last(&log, ADMIN).contains("پیدا نشد"));
    say(&bot, ADMIN, "AL").await;
    assert!(has(&log, ADMIN, &act("inf")));
    tap(&bot, ADMIN, &act("ext")).await;
    say(&bot, ADMIN, "30 10").await;
    let x = db.user(u.id).unwrap();
    assert_eq!(
        (x.limit_gb, (x.expires_at - u.expires_at) / 86_400),
        (60.0, 30)
    );
    // a name that is taken is asked again
    tap(&bot, ADMIN, &act("ren")).await;
    say(&bot, ADMIN, &other.username.to_uppercase()).await;
    assert_eq!(db.user(u.id).unwrap().username, "ali");
    say(&bot, ADMIN, "sara22").await;
    assert_eq!(db.user(u.id).unwrap().username, "sara22");
    db.exec("UPDATE users SET used_bytes=5 WHERE id=?1", &[&u.id])
        .unwrap();
    for d in ["rst", "tgl", "rgn"] {
        tap(&bot, ADMIN, &act(d)).await;
    }
    let x = db.user(u.id).unwrap();
    assert_eq!(
        (x.used_bytes, x.enabled, x.code == u.code),
        (0, false, false)
    );
    tap(&bot, ADMIN, &act("del")).await;
    assert!(db.user(u.id).is_some(), "asked first");
    tap(&bot, ADMIN, &act("dly")).await;
    assert!(db.user(u.id).is_none() && db.user(other.id).is_some());
    let done: Vec<(String, String)> = db
        .rows(
            "SELECT actor, path FROM audit WHERE method='BOT' ORDER BY id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let paths: Vec<&str> = done.iter().map(|x| x.1.as_str()).collect();
    let id = u.id;
    let want = [
        "account:new".to_string(),
        "account:new".into(),
        format!("account:{}:extend", id),
        format!("account:{}:rename", id),
        format!("account:{}:rename", id),
        format!("u:rst:{}", id),
        format!("u:tgl:{}", id),
        format!("u:rgn:{}", id),
        format!("u:dly:{}", id),
    ];
    assert_eq!(paths, want);
    assert!(done.iter().all(|x| x.0 == format!("telegram:{}", ADMIN)));
}

/// The app's files come to the bot from the owner, each in its step; customers get them from Telegram by their id
#[tokio::test]
async fn the_owner_sends_the_app_files() {
    let (bot, log) = bot().await;
    let doc = |who: i64, id: &str, name: &str| {
        json!({"message_id": 50, "from": {"id": who, "first_name": "A"}, "chat": {"id": who},
        "document": {"file_id": id, "file_name": name, "file_size": 38_200_000}})
    };
    let c = 8301;
    meet(&bot, c, "Cat");
    bot.db().set("app_link", "https://example.com/app");
    tap(&bot, c, "app").await;
    assert!(has(&log, c, "https://example.com/app") && !has(&log, c, "apk:windows"));
    tap(&bot, ADMIN, "f:new").await;
    bot.on_message(&doc(ADMIN, "X1", "notes.txt")).await;
    assert!(last(&log, ADMIN).contains("این فایل نیست") && last(&log, ADMIN).contains("arm64"));
    bot.on_message(&doc(ADMIN, "A64", "KankiVPN-1.36.0-arm64-v8a.apk"))
        .await;
    assert!(last(&log, ADMIN).contains("armv7"));
    tap(&bot, ADMIN, "f:skip").await;
    assert!(last(&log, ADMIN).contains("ویندوز"));
    bot.on_message(&doc(ADMIN, "WIN", "KankiVPN-Setup-1.36.0.exe"))
        .await;
    let files = || -> Vec<(String, String, String)> {
        crate::apps::list(&bot.app)
            .into_iter()
            .map(|f| (f.abi, f.tg, f.version))
            .collect()
    };
    let one = |a: &str, b: &str| (a.to_string(), b.to_string(), "1.36.0".to_string());
    assert_eq!(files(), [one("arm64-v8a", "A64"), one("windows", "WIN")]);
    // nothing on the server, so no download link on the subscription page
    assert_eq!(crate::apps::sub_info(&bot.app, "x"), json!([]));
    tap(&bot, c, "app").await;
    let t = plain(&last(&log, c));
    assert!(
        t.contains("1.36.0") && has(&log, c, "apk:arm64-v8a") && has(&log, c, "apk:windows"),
        "{}",
        t
    );
    assert!(buttons(&log, c)
        .iter()
        .any(|b| b.0.contains("38.2 مگابایت")));
    tap(&bot, c, "apk:arm64-v8a").await;
    let sent = log
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|x| x.0 == "sendDocument")
        .unwrap()
        .1
        .clone();
    assert_eq!(
        (&sent["document"], &sent["chat_id"]),
        (&json!("A64"), &json!(c))
    );
    // a newer file takes the old one's place, one can be deleted, and a customer cannot send any
    tap(&bot, ADMIN, "f:new").await;
    bot.on_message(&doc(ADMIN, "A64b", "KankiVPN-1.36.0-arm64.apk"))
        .await;
    tap(&bot, ADMIN, "f:del:windows").await;
    tap(&bot, c, "f:new").await;
    bot.on_message(&doc(c, "EVIL", "a.apk")).await;
    assert_eq!(files(), [one("arm64-v8a", "A64b")]);
}

/// A message to everybody: copied to each, pinned when asked, and whoever blocked the bot is noted
#[tokio::test]
async fn a_message_to_everybody() {
    let (bot, log) = bot().await;
    for c in [7001, 7002] {
        meet(&bot, c, "Sara");
    }
    tap(&bot, ADMIN, "say:pin").await;
    bot.on_message(&json!({"message_id": 44, "from": {"id": ADMIN, "first_name": "A"}, "chat": {"id": ADMIN}, "photo": [{"file_id": "p"}], "caption": "سلام"})).await;
    for c in [7001, 7002] {
        assert_eq!(
            (
                count(&log, "copyMessage", c),
                count(&log, "pinChatMessage", c)
            ),
            (1, 1)
        );
    }
    assert!(plain(&last(&log, ADMIN)).contains("برای: <b>3 نفر</b>"));
    // one message only: the next one is not sent to anybody
    say(&bot, ADMIN, "x").await;
    assert_eq!(count(&log, "copyMessage", 7001), 1);
}

/// The buttons under a message to all are the ones the owner switched on; a tap opens their page as a new message, so the
/// message stays in the chat
#[tokio::test]
async fn a_message_to_everybody_carries_the_chosen_buttons() {
    let (bot, log) = bot().await;
    let c = 7003;
    meet(&bot, c, "Sara");
    bot.db().set("support", "@kanki_support");
    let sent = || {
        let all = log.lock().unwrap();
        let v = all
            .iter()
            .rev()
            .find(|(m, v)| m == "copyMessage" && v["chat_id"] == c);
        v.unwrap().1["reply_markup"]["inline_keyboard"].clone()
    };
    tap(&bot, ADMIN, "a:say").await;
    tap(&bot, ADMIN, "say:send:").await;
    say(&bot, ADMIN, "سلام").await;
    assert_eq!(sent(), Value::Null, "none by default");
    // one on, a second on, the first off again
    tap(&bot, ADMIN, "a:say").await;
    for (at, next) in [(0, "say:with:u"), (1, "say:with:us")] {
        assert_eq!(buttons(&log, ADMIN)[at].1, next);
        tap(&bot, ADMIN, next).await;
    }
    assert_eq!(buttons(&log, ADMIN)[0].1, "say:with:s");
    tap(&bot, ADMIN, "say:pin:us").await;
    say(&bot, ADMIN, "سلام").await;
    let kb = sent();
    assert_eq!(
        (does(&kb[0][0]), does(&kb[1][0])),
        (
            "new:ed:u".to_string(),
            "https://t.me/kanki_support".to_string()
        )
    );
    let (edits, new) = (
        count(&log, "editMessageText", c),
        count(&log, "sendMessage", c),
    );
    tap(&bot, c, "new:ed:u").await;
    assert!(last(&log, c).contains("آپدیت ساب‌لینک و رفع مشکل"));
    assert_eq!(
        (
            count(&log, "editMessageText", c),
            count(&log, "sendMessage", c)
        ),
        (edits, new + 1)
    );
    // an owner's page is not opened by the prefix for a customer
    tap(&bot, c, "new:say:send:u").await;
    assert!(!last(&log, c).contains("پیام را بفرستید"));
}

/// Two owners change the tutorials at the same moment: neither loses the other's
#[test]
fn tutorials_changed_at_once_are_all_kept() {
    let app = crate::test_app();
    let add = |i: i64| {
        let bot = bot_at(app.clone(), "http://127.0.0.1:1", "T");
        std::thread::spawn(move || {
            let mut g = bot.guides();
            g.push(json!({"id": i}));
            drop(g);
            bot.edit_guides(|x| x.push(json!({"id": i})));
        })
    };
    let all: Vec<_> = (0..8).map(add).collect();
    all.into_iter().for_each(|t| t.join().unwrap());
    assert_eq!(bot_at(app, "http://127.0.0.1:1", "T").guides().len(), 8);
}
