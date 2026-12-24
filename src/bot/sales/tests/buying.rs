//! The shop up to the receipt: the plans and their prices, codes, custom plans, and one receipt at a time
use super::*;

/// «خرید اشتراک»: the three tiers one a row, then the mini app's shop; a tier opens its own plans, then its custom plan
#[tokio::test]
async fn the_shop_shows_the_tiers_then_the_plans_of_one() {
    let (bot, log) = bot().await;
    let db = bot.db();
    db.set("sub_base", "https://sub.example.com");
    crate::shop::curated_once(db);
    let c = 7201;
    meet(&bot, c, "Sara");
    tap(&bot, c, "buy").await;
    assert_eq!(last(&log, c), BUY_HEAD);
    let shown: Vec<(String, String)> = buttons(&log, c)
        .into_iter()
        .map(|b| (plain(&b.0), b.1))
        .collect();
    let want = [
        ("⚡ اپ اختصاصی Kanki VPN (اندروید و ویندوز)", "psv:0:vip"),
        ("🔹 Amnezia و WireGuard (همه‌ی دستگاه‌ها)", "psv:0:pro"),
        ("🔸 اشتراک V2Ray (به‌صرفه، همه‌ی دستگاه‌ها)", "psv:0:basic"),
        (
            "✨ خرید گرافیکی و ساخت پلن دلخواه (وب‌اپ)",
            "https://sub.example.com/tg/?buy=1",
        ),
        ("↩️ بازگشت", "home"),
    ];
    assert_eq!(shown, want.map(|(a, b)| (a.to_string(), b.to_string())));
    assert!(last_kb(&log, c).iter().all(|r| r.len() == 1));
    for (tier, plans) in [
        (
            "vip",
            [
                "50 گیگ · 30 روزه · 1 کاربر | 190,000 ت",
                "🔥 100 گیگ · 30 روزه · 2 کاربر | 270,000 ت (پرفروش)",
                "200 گیگ · 60 روزه · 2 کاربر | 470,000 ت",
                "⭐ 300 گیگ · 90 روزه · 3 کاربر | 680,000 ت (به‌صرفه‌ترین)",
            ],
        ),
        (
            "basic",
            [
                "30 گیگ · 30 روزه · 1 کاربر | 90,000 ت",
                "🔥 60 گیگ · 30 روزه · 2 کاربر | 140,000 ت (پرفروش)",
                "120 گیگ · 60 روزه · 2 کاربر | 250,000 ت",
                "⭐ 200 گیگ · 90 روزه · 3 کاربر | 370,000 ت (به‌صرفه‌ترین)",
            ],
        ),
    ] {
        tap(&bot, c, &format!("psv:0:{}", tier)).await;
        let bs = buttons(&log, c);
        let shown: Vec<String> = bs[..4].iter().map(|b| plain(&b.0)).collect();
        assert_eq!(shown, plans, "{}", tier);
        assert!(
            bs[..4]
                .iter()
                .all(|b| b.1.starts_with("pl:") && b.1.ends_with(":0") && b.2 == GREEN),
            "{:?}",
            bs
        );
        let custom = format!("https://sub.example.com/tg/?buy=1&shop={}&tab=custom", tier);
        assert_eq!(
            (bs[4].1.as_str(), bs[5].1.as_str()),
            (custom.as_str(), "psv:0:")
        );
        let head = last(&log, c);
        assert!(
            head.starts_with(&tier_head(&bot.app, tier).replace(RLM, ""))
                && head.ends_with("\n\n👇 پلن خود را انتخاب کنید:"),
            "{}",
            head
        );
    }
    // a first-purchase discount says so once, and never on a renewal
    assert!(bot.give_offer(c, 15, 3600));
    tap(&bot, c, "psv:0:vip").await;
    assert!(plain(&last(&log, c)).contains("🎁 تخفیف خرید اول: <b>15%</b>"));
    let u = account(&bot, c, "vip", "order #1");
    tap(&bot, c, &format!("rnw:{}", u.id)).await;
    assert!(!last(&log, c).contains("تخفیف خرید اول"));
}

/// The subscription page's «renew»: the customer's own accounts, each a tap away from its renewal; nobody else's
#[tokio::test]
async fn the_page_opens_the_renewals_of_its_customer() {
    let (bot, log) = bot().await;
    crate::shop::curated_once(bot.db());
    let (c, other) = (7352, 7353);
    meet(&bot, c, "Ali");
    meet(&bot, other, "Sara");
    let u = account(&bot, c, "basic", "order #1");
    say(&bot, c, "/start renew").await;
    assert!(
        has(&log, c, &format!("rnw:{}", u.id)),
        "{:?}",
        buttons(&log, c)
    );
    say(&bot, other, "/start renew").await;
    assert!(has(&log, other, "buy") && !has(&log, other, &format!("rnw:{}", u.id)));
}

/// Every plan's invoice: what it is, its price, a button for each open way of paying
#[tokio::test]
async fn an_invoice_says_what_is_bought_and_how_it_is_paid() {
    let (bot, log) = bot().await;
    crate::shop::curated_once(bot.db());
    let c = 7351;
    meet(&bot, c, "Ali");
    for (p, _) in bot.plans(true) {
        tap(&bot, c, &format!("pl:{}:0", p.id)).await;
        let t = plain(&last(&log, c));
        let name = match p.service.as_str() {
            "basic" => "🔸 V2Ray",
            "pro" => "🔹 Amnezia و WireGuard",
            _ => "⚡ Kanki VPN",
        };
        let want = format!(
            "<b>🧾 فاکتور خرید</b>\n\n▫️ سرویس: <b>{}</b>\n▫️ حجم: <b>{} گیگ</b>\n▫️ مدت: <b>{} روز</b>\n▫️ کاربر همزمان: <b>{}</b>\n\n💰 مبلغ: <b>{}</b>",
            name, p.gb, p.days, p.conns, toman(p.toman)
        );
        assert!(t.starts_with(&want), "{}\n{}", t, want);
        let pay: Vec<String> = buttons(&log, c).into_iter().map(|b| b.1).collect();
        assert_eq!(pay, ["pay:card", "disc", "home"]);
    }
    // nothing is on sale without a way to pay it: a switched-off card is not offered, nor taken from an old button
    bot.db().set("card_on", "0");
    let id = bot.plans(true)[0].0.id;
    tap(&bot, c, &format!("pl:{}:0", id)).await;
    assert!(!has(&log, c, "pay:card"));
    tap(&bot, c, "pay:card").await;
    assert!(last(&log, c).contains("این روش پرداخت الان فعال نیست"));
}

/// With one tier on sale «buy» opens on its plans; a renewal lists only its account's tier, and a plan of another tier is
/// refused whichever button carries it (that is an upgrade)
#[tokio::test]
async fn a_renewal_stays_in_its_tier() {
    let (bot, log) = bot().await;
    let (basic, vip) = (
        plan(&bot, "basic", 30.0, 85_000),
        plan(&bot, "vip", 50.0, 190_000),
    );
    let c = 7101;
    meet(&bot, c, "Nima");
    let u = account(&bot, c, "basic", "order #1");
    tap(&bot, c, &format!("rnw:{}", u.id)).await;
    assert!(has(&log, c, &format!("pl:{}:{}", basic, u.id)));
    assert!(!has(&log, c, &format!("pl:{}:{}", vip, u.id)));
    tap(&bot, c, &format!("pl:{}:{}", vip, u.id)).await;
    assert!(last(&log, c).contains("این پلن الان ارائه نمی‌شود"));
    // the same from the mini app: nothing is paid
    bot.start_purchase(c, vip, u.id).await;
    tap(&bot, c, "pay:card").await;
    assert!(last(&log, c).contains("این پلن برای این خرید نیست"));
    // somebody else's account is never renewed by a button that names it
    meet(&bot, 7102, "Reza");
    tap(&bot, 7102, &format!("pl:{}:{}", basic, u.id)).await;
    tap(&bot, 7102, "pay:card").await;
    receipt(&bot, 7102).await;
    assert_eq!(orders_of(&bot, 7102) + orders_of(&bot, c), 0);
    // one tier left: straight to its plans
    bot.db()
        .exec("UPDATE plans SET active=0 WHERE id=?1", &[&basic])
        .unwrap();
    tap(&bot, c, "buy").await;
    assert!(
        has(&log, c, &format!("pl:{}:0", vip)),
        "{:?}",
        buttons(&log, c)
    );
    // and none: said so, with the way home
    bot.db().exec("UPDATE plans SET active=0", &[]).unwrap();
    tap(&bot, c, "buy").await;
    assert!(last(&log, c).contains("الان پلنی برای فروش نیست") && has(&log, c, "home"));
}

/// A plan the customer put together in the mini app: its invoice in the chat, one account with exactly that, and it is
/// sold only at today's price
#[tokio::test]
async fn a_custom_plan_is_bought_at_todays_price() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let c = 7001;
    meet(&bot, c, "Sara");
    let id = crate::shop::custom_plan(db, "vip", 25, 30, 1).unwrap();
    assert!(bot.start_purchase(c, id, 0).await);
    let price = crate::shop::pricing(db).price("vip", 25.0, 30, 1, true);
    assert!(last(&log, c).contains(&toman(price)), "{}", last(&log, c));
    tap(&bot, c, "pay:card").await;
    receipt(&bot, c).await;
    tap(&bot, ADMIN, &format!("ap:{}", last_order(&bot, c).id)).await;
    let u = db.users_of_tg(c).remove(0);
    assert_eq!(
        (u.limit_gb, u.max_conn, u.tier()),
        (25.0, 1, crate::access::Tier::Vip)
    );
    // renewed with a plan for two: more volume and two users, still one account
    let two = plan(&bot, "vip", 50.0, 300_000);
    db.exec("UPDATE plans SET conns=2 WHERE id=?1", &[&two])
        .unwrap();
    let o = by_card(&bot, c, two, u.id).await;
    tap(&bot, ADMIN, &format!("ap:{}", o)).await;
    let u = db.user(u.id).unwrap();
    assert_eq!(
        (u.limit_gb, u.max_conn, db.users_of_tg(c).len()),
        (75.0, 2, 1)
    );
    // the row of an earlier custom purchase stays for its order, but is for sale only at today's price
    db.exec("UPDATE plans SET toman=toman-5000 WHERE id=?1", &[&id])
        .unwrap();
    assert!(bot.plan_on_sale(id).is_none() && bot.plan(id).is_some());
    db.exec("UPDATE plans SET toman=toman+5000 WHERE id=?1", &[&id])
        .unwrap();
    assert!(bot.plan_on_sale(id).is_some());
    db.set("cp_on", "0");
    assert!(bot.plan_on_sale(id).is_none());
}

fn code(bot: &Bot, name: &str, pct: i64, uses: i64) {
    bot.db()
        .exec(
            "INSERT INTO discounts(code,percent,uses_left) VALUES(?1,?2,?3)",
            &[&name, &pct, &uses],
        )
        .unwrap();
}

/// A code: taken on the invoice, refused with its reason, asked again at the payment, and its last use goes to one order
#[tokio::test]
async fn a_code_is_checked_when_typed_and_when_paid() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let p = plan(&bot, "vip", 10.0, 100_000);
    let c = 5001;
    meet(&bot, c, "Sara");
    let type_code = |who: i64, x: &'static str| {
        let bot = bot.clone();
        async move {
            tap(&bot, who, &format!("pl:{}:0", p)).await;
            tap(&bot, who, "disc").await;
            say(&bot, who, x).await;
        }
    };
    code(&bot, "OFF50", 50, 1);
    type_code(c, "off50").await;
    let t = plain(&last(&log, c));
    assert!(
        t.contains("<s>100,000 تومان</s> <b>50,000 تومان</b>")
            && t.contains("🎟 کد تخفیف: <b>50%</b>"),
        "{}",
        t
    );
    // the code is on the purchase: no second one
    assert!(!has(&log, c, "disc"));
    tap(&bot, c, "pay:card").await;
    assert!(last(&log, c).contains("50,000 تومان"));
    // deleted before the payment starts: told, and the price without it
    code(&bot, "GONE", 20, 5);
    meet(&bot, 5002, "Ali");
    type_code(5002, "gone").await;
    db.exec("DELETE FROM discounts WHERE code='GONE'", &[])
        .unwrap();
    tap(&bot, 5002, "pay:card").await;
    let said: Vec<String> = log
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, v)| v["chat_id"] == 5002)
        .map(|(_, v)| v["text"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(said.iter().any(|t| t.contains("کد GONE دیگر معتبر نیست")));
    assert!(last(&log, 5002).contains("<b>100,000 تومان</b>"));
    // the last use of a code: two people at the payment, one gets it
    db.set("stars_on", "1");
    prices(&bot);
    for who in [5003, 5004] {
        meet(&bot, who, "Nika");
        type_code(who, "OFF50").await;
        tap(&bot, who, "pay:stars").await;
    }
    assert_eq!(
        last_order(&bot, 5003).deal,
        Deal {
            pct: 50,
            key: "code:OFF50".into()
        }
    );
    assert_eq!(
        last_order(&bot, 5004).deal,
        Deal::default(),
        "{}",
        last(&log, 5004)
    );
    // five wrong tries an hour
    meet(&bot, 5005, "Nima");
    for _ in 0..5 {
        type_code(5005, "GUESS").await;
        assert!(last(&log, 5005).contains("معتبر نیست"));
    }
    type_code(5005, "GUESS").await;
    assert!(last(&log, 5005).contains("یک ساعت بعد"));
}

/// Many orders at the same moment take the last use of a code once
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_last_use_of_a_code_goes_to_one_order() {
    let (bot, _log) = bot().await;
    let id = plan(&bot, "vip", 10.0, 100_000);
    code(&bot, "LAST", 50, 1);
    let mut tasks = vec![];
    for i in 0..12 {
        let b = bot.clone();
        tasks.push(tokio::task::spawn_blocking(move || {
            let p = b.plan(id).unwrap();
            let pe = Pending {
                plan: id,
                code: "LAST".into(),
                pct: 50,
                ..Default::default()
            };
            let (toman, deal) = b.price(5200 + i, &p, &pe);
            let q = Quoted {
                pe,
                toman,
                deal,
                at: now(),
            };
            b.new_order(5200 + i, &p, &q, Paid::Later("stars")).is_ok()
        }));
    }
    let mut got = 0;
    for t in tasks {
        got += i32::from(t.await.unwrap());
    }
    assert_eq!(got, 1);
}

/// The rules a code can carry, each said in words
#[tokio::test]
async fn a_code_is_only_for_what_it_was_made_for() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let (vip, pro) = (
        plan(&bot, "vip", 10.0, 100_000),
        plan(&bot, "pro", 10.0, 80_000),
    );
    let (c, other) = (5101, 5102);
    meet(&bot, c, "Sara");
    meet(&bot, other, "Reza");
    let u = account(&bot, c, "vip", "order #1");
    let pe = |plan: i64, renew: i64| {
        let pe = if renew > 0 {
            Pending::renew(renew)
        } else {
            Pending::default()
        };
        Pending { plan, ..pe }
    };
    for (name, set) in [
        ("ONLYVIP", "tiers='vip'"),
        ("RENEWALS", "applies='renew'"),
        ("NEWONES", "applies='new'"),
        ("SARAS", "tg=5101"),
        ("ONCE", "per_user=1"),
        ("OVER", "expires=1"),
    ] {
        code(&bot, name, 20, -1);
        db.exec(
            &format!("UPDATE discounts SET {} WHERE code=?1", set),
            &[&name],
        )
        .unwrap();
    }
    for (who, name, pe, good) in [
        (c, "ONLYVIP", pe(vip, 0), true),
        (c, "ONLYVIP", pe(pro, 0), false),
        (c, "RENEWALS", pe(vip, u.id), true),
        (c, "RENEWALS", pe(vip, 0), false),
        (c, "NEWONES", pe(vip, 0), true),
        (c, "NEWONES", pe(vip, u.id), false),
        (c, "SARAS", pe(vip, 0), true),
        (other, "SARAS", pe(vip, 0), false),
        (c, "ONCE", pe(vip, 0), true),
        (c, "OVER", pe(vip, 0), false),
    ] {
        let r = bot.code_for(who, name, &pe);
        assert_eq!(r.is_ok(), good, "{} {}: {:?}", who, name, r);
        assert!(r.is_ok_and(|p| p == 20) || !good);
    }
    // used once by this person: not again, but still by another one
    tap(&bot, c, &format!("pl:{}:0", vip)).await;
    tap(&bot, c, "disc").await;
    say(&bot, c, "ONCE").await;
    tap(&bot, c, "pay:card").await;
    receipt(&bot, c).await;
    assert_eq!(last_order(&bot, c).amount, 80_000);
    assert!(
        last(&log, ADMIN).contains("🎟 ONCE (20%)"),
        "{}",
        last(&log, ADMIN)
    );
    assert!(bot.code_for(c, "ONCE", &pe(vip, 0)).is_err());
    assert_eq!(bot.code_for(other, "ONCE", &pe(vip, 0)), Ok(20));
}

/// A receipt is for what the customer was told to pay, whatever changed since; the same picture never stands for two
/// orders, whoever sends it
#[tokio::test]
async fn a_receipt_is_for_its_own_quote_and_counts_once() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let (cheap, dear) = (
        plan(&bot, "vip", 10.0, 100_000),
        plan(&bot, "vip", 90.0, 900_000),
    );
    let (a, z) = (7711, 7712);
    meet(&bot, a, "Ali");
    meet(&bot, z, "Zed");
    // told to pay the cheap plan; the dear one opened and the cheap one's price raised before the receipt
    tap(&bot, a, &format!("pl:{}:0", cheap)).await;
    tap(&bot, a, "pay:card").await;
    assert!(last(&log, a).contains("6037000011112222") && last(&log, a).contains("100,000 تومان"));
    tap(&bot, a, &format!("pl:{}:0", dear)).await;
    db.exec("UPDATE plans SET toman=150000 WHERE id=?1", &[&cheap])
        .unwrap();
    // a word is not a receipt
    say(&bot, a, "واریز کردم").await;
    assert!(last(&log, a).contains("عکس رسید") && orders_of(&bot, a) == 0);
    photo(&bot, a, "R-one", 90_001).await;
    let first = last_order(&bot, a);
    assert_eq!(
        (first.plan, first.amount, first.status.as_str()),
        (cheap, 100_000, "pending")
    );
    // another customer sends the very same picture: refused, and their own one is taken after it
    tap(&bot, z, &format!("pl:{}:0", dear)).await;
    tap(&bot, z, "pay:card").await;
    photo(&bot, z, "R-one", 90_001).await;
    assert!(last(&log, z).contains("قبلاً ثبت شده") && orders_of(&bot, z) == 0);
    // the same picture uploaded again (a new id, the same size): taken, and the admin is told of the first one
    photo(&bot, z, "R-two", 90_001).await;
    assert_eq!(orders_of(&bot, z), 1);
    let seen = plain(&last(&log, ADMIN));
    for x in [
        format!("#{}", first.id),
        "اولین خرید".into(),
        "900,000".into(),
    ] {
        assert!(seen.contains(&x), "{}: {}", x, seen);
    }
    // a rejected receipt may be sent once more
    tap(&bot, ADMIN, &format!("rj:{}", first.id)).await;
    tap(&bot, a, &format!("pl:{}:0", cheap)).await;
    tap(&bot, a, "pay:card").await;
    photo(&bot, a, "R-one", 90_001).await;
    assert_eq!(
        (orders_of(&bot, a), last_order(&bot, a).amount),
        (2, 150_000)
    );
    assert!(last(&log, ADMIN).contains("1 رسید ردشده"));
}

/// One receipt at a time: until the owner decided, the customer buys nothing and sends no second receipt; then both work
/// again. Other customers are never held
#[tokio::test]
async fn one_receipt_waits_and_nothing_else_is_bought() {
    let (bot, log) = bot().await;
    let db = bot.db();
    db.set("stars_on", "1");
    prices(&bot);
    let p = plan(&bot, "vip", 10.0, 100_000);
    let (c, other) = (7741, 7742);
    meet(&bot, c, "Sara");
    meet(&bot, other, "Ali");
    let u = account(&bot, c, "basic", "order #1");
    // a Stars invoice from before the receipt
    tap(&bot, c, &format!("pl:{}:0", p)).await;
    tap(&bot, c, "pay:stars").await;
    let stars = last_order(&bot, c);
    let first = by_card(&bot, c, p, 0).await;
    assert!(bot.in_review(c) && !bot.in_review(other));
    let had = orders_of(&bot, c);
    // every way into the shop says so and starts nothing
    for d in [
        "buy".to_string(),
        "psv:0:vip".into(),
        format!("pl:{}:0", p),
        "pay:card".into(),
        "pay:stars".into(),
        format!("rnw:{}", u.id),
        format!("upg:{}", u.id),
        format!("upq:{}:{}", u.id, p),
    ] {
        tap(&bot, c, &d).await;
        assert_eq!(last(&log, c), IN_REVIEW, "{}", d);
    }
    say(&bot, c, "/start buy").await;
    assert_eq!(last(&log, c), IN_REVIEW);
    // a second picture, even for a purchase that was open before: no second order
    let q = Quoted {
        pe: Pending {
            plan: p,
            ..Default::default()
        },
        toman: 100_000,
        deal: Deal::default(),
        at: now(),
    };
    bot.ask(c, Wait::Receipt(Box::new(q)));
    receipt(&bot, c).await;
    assert_eq!(
        (last(&log, c).as_str(), orders_of(&bot, c)),
        (IN_REVIEW, had)
    );
    // nor is the earlier Stars invoice paid meanwhile
    let nonce = stars.reference.split_whitespace().collect::<Vec<_>>();
    bot.on_pre_checkout(&json!({"id": "p", "from": {"id": c}, "currency": "XTR", "total_amount": nonce[1].parse::<i64>().unwrap(),
        "invoice_payload": format!("kk:{}:{}", stars.id, nonce[0])})).await;
    let asked = log.lock().unwrap().last().unwrap().clone();
    assert_eq!(
        (asked.0.as_str(), &asked.1["ok"]),
        ("answerPreCheckoutQuery", &json!(false))
    );
    // the customer's services, help and everything else stay open
    tap(&bot, c, "my").await;
    assert!(has(&log, c, &format!("acc:{}", u.id)));
    // somebody else buys as always
    assert!(by_card(&bot, other, p, 0).await > first);
    // decided (either way): the shop is open again
    tap(&bot, ADMIN, &format!("rj:{}", first)).await;
    let second = by_card(&bot, c, p, 0).await;
    assert!(second > first);
    tap(&bot, ADMIN, &format!("ap:{}", second)).await;
    assert_eq!(bot.order(second).unwrap().status, "done");
    tap(&bot, c, "buy").await;
    assert_ne!(last(&log, c), IN_REVIEW);
}

/// Many receipts of one person at the same moment make one order
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn receipts_sent_at_once_make_one_order() {
    let (bot, _log) = bot().await;
    let p = plan(&bot, "vip", 10.0, 100_000);
    let c = 7751;
    meet(&bot, c, "Sara");
    let mut tasks = vec![];
    for i in 0..12 {
        let b = bot.clone();
        tasks.push(tokio::spawn(async move {
            let q = Quoted {
                pe: Pending { plan: p, ..Default::default() },
                toman: 100_000,
                deal: Deal::default(),
                at: now(),
            };
            let f = json!({"from": {"id": c}, "photo": [{"file_id": "f", "file_unique_id": format!("U{}", i), "file_size": i}]});
            b.got_receipt(c, c, "Sara", q, &f).await
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    assert_eq!(orders_of(&bot, c), 1);
}

/// A rejected receipt is told to its customer; after two in a day no more are taken
#[tokio::test]
async fn rejected_receipts_stop_more_fake_ones() {
    let (bot, log) = bot().await;
    let p = plan(&bot, "vip", 30.0, 85_000);
    let c = 7841;
    meet(&bot, c, "Fake");
    for i in 0..2 {
        let o = by_card(&bot, c, p, 0).await;
        tap(&bot, ADMIN, &format!("rj:{}", o)).await;
        let t = last(&log, c);
        assert!(t.contains("رسید شما تأیید نشد"), "{}", t);
        assert_eq!(t.contains("24 ساعت"), i == 1, "{}", t);
        // approve after the rejection changes nothing
        tap_id(&bot, ADMIN, &format!("ap:{}", o), "late").await;
        assert!(answers(&log, "late")[0].contains("قبلاً بررسی شده"));
        assert_eq!(bot.order(o).unwrap().status, "rejected");
    }
    tap(&bot, c, &format!("pl:{}:0", p)).await;
    tap(&bot, c, "pay:card").await;
    receipt(&bot, c).await;
    assert_eq!(orders_of(&bot, c), 2);
    assert!(last(&log, c).contains("ارسال رسید بسته است"));
    assert!(bot.db().users_of_tg(c).is_empty());
}

/// Closed sales: an old button sells nothing, except to the owner who tries it
#[tokio::test]
async fn closed_sales_sell_nothing() {
    let (bot, log) = bot().await;
    let p = plan(&bot, "vip", 30.0, 85_000);
    let c = 7843;
    meet(&bot, c, "Sara");
    meet(&bot, ADMIN, "Admin");
    bot.db().set("sales_on", "0");
    for d in [
        "buy".to_string(),
        format!("pl:{}:0", p),
        "pay:card".into(),
        "rnw:1".into(),
    ] {
        tap(&bot, c, &d).await;
        assert_eq!(last(&log, c), SALES_CLOSED, "{}", d);
    }
    assert!(bot.pend.lock().unwrap().is_empty());
    tap(&bot, ADMIN, &format!("pl:{}:0", p)).await;
    assert!(last(&log, ADMIN).contains("فاکتور خرید"));
}

/// Unpaid orders are over after a day, and a purchase nobody touched is dropped
#[tokio::test]
async fn what_nobody_paid_is_closed() {
    let (bot, _log) = bot().await;
    let p = plan(&bot, "vip", 30.0, 85_000);
    let (old, new) = (
        order(&bot, 1, p, "new", 0, "waiting"),
        order(&bot, 1, p, "new", 0, "waiting"),
    );
    bot.db()
        .exec(
            "UPDATE orders SET created=?1 WHERE id=?2",
            &[&(now() - 2 * 86_400), &old],
        )
        .unwrap();
    bot.expire_waiting(now());
    let status = |id: i64| bot.order(id).unwrap().status;
    assert_eq!(
        (status(old).as_str(), status(new).as_str()),
        ("expired", "waiting")
    );
    bot.set_pending(
        1,
        Pending {
            at: now() - PEND_TTL - 1,
            ..Default::default()
        },
    );
    bot.set_pending(2, Pending::default());
    bot.prune_pend(now());
    let left: Vec<i64> = bot.pend.lock().unwrap().keys().copied().collect();
    assert_eq!(left, [2]);
}
