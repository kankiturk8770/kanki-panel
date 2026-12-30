//! What a paid order gives: the account of its tier, once, whole or not at all; its message, its guides and the upgrade
use super::*;
use crate::access::Tier;

/// An order that is approved and not delivered yet, of a plan of `service`
fn approved(bot: &Bot, tg: i64, service: &str, kind: &str, target: i64) -> (i64, i64) {
    let p = plan(bot, service, 20.0, 100_000);
    (order(bot, tg, p, kind, target, "approved"), p)
}

fn status(bot: &Bot, id: i64) -> String {
    bot.order(id).unwrap().status
}

/// Bought, approved, delivered: the buyer gets one account of the plan, the owner's copy says when, a second tap changes
/// nothing
#[tokio::test]
async fn an_approval_delivers_and_says_so() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let p = plan(&bot, "basic", 30.0, 85_000);
    let c = 7101;
    meet(&bot, c, "Nima");
    let o = by_card(&bot, c, p, 0).await;
    let ask = buttons(&log, ADMIN);
    assert!(
        ask.contains(&("✅ تأیید".into(), format!("ap:{}", o), GREEN.into())),
        "{:?}",
        ask
    );
    assert!(
        ask.contains(&("❌ رد".into(), format!("rj:{}", o), RED.into())),
        "{:?}",
        ask
    );
    tap_id(&bot, ADMIN, &format!("ap:{}", o), "qap").await;
    assert_eq!(
        answers(&log, "qap"),
        ["✅ سفارش تأیید شد؛ کانفیگ برای مشتری ارسال می‌شود"]
    );
    let mine = last_msg(&log, ADMIN);
    let t = mine["caption"].as_str().or(mine["text"].as_str()).unwrap();
    assert!(
        t.contains("تأیید و تحویل شد") && t.contains("ساعت"),
        "{}",
        t
    );
    assert!(
        mine.get("reply_markup").is_none(),
        "no approve / reject buttons left: {}",
        mine
    );
    let u = db.users_of_tg(c).remove(0);
    assert_eq!(
        (u.protocols.as_str(), u.tier(), u.limit_gb),
        ("xray,hy2", Tier::Basic, 30.0)
    );
    let t = last(&log, c);
    assert!(
        t.contains("خرید شما انجام شد") && t.contains("/sub/h/"),
        "{}",
        t
    );
    tap_id(&bot, ADMIN, &format!("ap:{}", o), "again").await;
    assert_eq!(answers(&log, "again"), ["این سفارش قبلاً بررسی شده."]);
    assert_eq!(db.users_of_tg(c).len(), 1);
    // an order that is gone (its account was deleted): said so
    tap_id(&bot, ADMIN, "ap:99999", "gone").await;
    assert!(answers(&log, "gone")[0].contains("دیگر وجود ندارد"));
}

/// Many deliveries of one order at the same moment make one account and take one use of its code; a rejected order is
/// never delivered
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_order_delivered_at_once_many_times_gives_one_account() {
    let (bot, _log) = bot().await;
    let db = bot.db();
    db.exec(
        "INSERT INTO discounts(code,percent,uses_left) VALUES('ONCE10',10,5)",
        &[],
    )
    .unwrap();
    let c = 7801;
    meet(&bot, c, "Reza");
    let (o, _) = approved(&bot, c, "vip", "new", 0);
    db.exec(
        "UPDATE orders SET deal='code:ONCE10', pct=10 WHERE id=?1",
        &[&o],
    )
    .unwrap();
    let mut tasks = vec![];
    for _ in 0..12 {
        let b = bot.clone();
        tasks.push(tokio::spawn(async move { b.fulfill(o).await }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    let u = db.users_of_tg(c);
    assert_eq!((status(&bot, o).as_str(), u.len()), ("done", 1));
    assert!(
        u[0].code.len() == crate::db::CODE_DIGITS && u[0].code.bytes().all(|x| x.is_ascii_digit())
    );
    assert_eq!(
        db.count("SELECT uses_left FROM discounts WHERE code='ONCE10'"),
        4
    );
    let (bad, _) = approved(&bot, 7802, "vip", "new", 0);
    db.exec("UPDATE orders SET status='rejected' WHERE id=?1", &[&bad])
        .unwrap();
    bot.fulfill(bad).await;
    assert!(db.users_of_tg(7802).is_empty() && status(&bot, bad) == "rejected");
}

/// A delivery that fails half way leaves nothing behind (no account, no used code, no reward); the order stays open for the
/// owner as an error, and both sides are told
#[tokio::test]
async fn a_failed_delivery_rolls_everything_back() {
    let (bot, log) = bot().await;
    let db = bot.db();
    db.exec(
        "INSERT INTO discounts(code,percent,uses_left) VALUES('ROLL10',10,3)",
        &[],
    )
    .unwrap();
    let (host, c) = (7811, 7812);
    meet(&bot, host, "Ali");
    bot.touch(c, &json!({"id": c, "first_name": "Sara"}), host);
    db.exec("UPDATE bot_users SET ref_bank_gb=3 WHERE tg_id=?1", &[&c])
        .unwrap();
    // an upgrade of an account that is gone; an upgrade's plan bought as a new account; a plan that is gone
    let (up, p1) = approved(&bot, c, "vip", "upgrade", 424_242);
    let (abuse, p2) = approved(&bot, c, "vip", "new", 0);
    let (gone, p3) = approved(&bot, c, "vip", "new", 0);
    db.exec(
        "UPDATE orders SET deal='code:ROLL10', pct=10 WHERE id=?1",
        &[&up],
    )
    .unwrap();
    let of = |id: i64, account: &str| {
        db.exec(
            "UPDATE plans SET category=?1, gb=0, days=0, active=2 WHERE id=?2",
            &[&account, &id],
        )
        .unwrap()
    };
    of(p1, "upgrade:424242");
    of(p2, "upgrade:1");
    db.exec("DELETE FROM plans WHERE id=?1", &[&p3]).unwrap();
    for o in [up, abuse, gone] {
        bot.fulfill(o).await;
        assert_eq!(status(&bot, o), "error");
        assert!(last(&log, ADMIN).contains(&format!("سفارش #{} پرداخت شد ولی تحویل نشد", o)));
        assert!(last(&log, c).contains("پرداخت شما ثبت شد"));
    }
    assert!(db.users_of_tg(c).is_empty());
    assert_eq!(
        db.count("SELECT uses_left FROM discounts WHERE code='ROLL10'"),
        3
    );
    assert_eq!(
        db.count(
            "SELECT CAST(ref_bank_gb*10+ref_rewarded AS INTEGER) FROM bot_users WHERE tg_id=7812"
        ),
        30
    );
    // they are among the owner's open orders
    tap(&bot, ADMIN, "a:orders").await;
    assert!(has(&log, ADMIN, &format!("ap:{}", gone)));
}

/// A purchase gives only its tier's cores; a renewal with a higher tier raises the account, a lower one never lowers it; a
/// trial becomes exactly what was bought
#[tokio::test]
async fn the_account_follows_the_tier() {
    let (bot, _log) = bot().await;
    let db = bot.db();
    let now_is = |id: i64| {
        let u = db.user(id).unwrap();
        (u.protocols.clone(), u.tier(), u.strict)
    };
    let of = |s: &str, t: Tier| (s.to_string(), t, true);
    let (b1, p1) = (account(&bot, 1, "basic", ""), account(&bot, 2, "pro", ""));
    assert_eq!(now_is(b1.id), of("xray,hy2", Tier::Basic));
    assert_eq!(now_is(p1.id), of("awg,wg", Tier::Pro));
    // the same tier again: an admin's own change of the list stays
    db.exec("UPDATE users SET protocols='xray' WHERE id=?1", &[&b1.id])
        .unwrap();
    bot.set_service(b1.id, "basic", true).unwrap();
    assert_eq!(now_is(b1.id), of("xray", Tier::Basic));
    for (id, service, want) in [
        (b1.id, "pro", of("awg,wg", Tier::Pro)),
        (b1.id, "basic", of("awg,wg", Tier::Pro)),
        (p1.id, "vip", of("xray,hy2,awg,wg", Tier::Vip)),
    ] {
        bot.set_service(id, service, true).unwrap();
        assert_eq!(now_is(id), want, "{}", service);
    }
    // an account from before the tiers keeps its list until its renewal
    let old = account(&bot, 3, "pro", "");
    db.exec(
        "UPDATE users SET protocols='xray,hy2,awg,wg', strict=0 WHERE id=?1",
        &[&old.id],
    )
    .unwrap();
    let u = db.user(old.id).unwrap();
    assert!(u.shows_v2() && u.shows_wg() && !u.shows_code());
    bot.set_service(old.id, "pro", true).unwrap();
    assert_eq!(now_is(old.id), of("awg,wg", Tier::Pro));
    // a trial with every core bought as V2Ray
    let t = account(&bot, 4, "vip", "trial");
    bot.set_service(t.id, "basic", false).unwrap();
    assert_eq!(now_is(t.id), of("xray,hy2", Tier::Basic));
    assert!(bot.set_service(99_999, "basic", true).is_err());
}

/// Each tier is delivered only its own: V2Ray the link, آمنزیا و وایرگارد the backup and the configs page, Kanki VPN the
/// app and its code; in the message, its buttons, the account page and the subscription
#[tokio::test]
async fn a_delivery_has_only_what_its_tier_gives() {
    let (bot, log) = bot().await;
    let db = bot.db();
    for (k, v) in [
        ("sub_base", "https://sub.example.com"),
        ("app_link", "https://example.com/kanki.apk"),
        ("win_link", "https://example.com/KankiVPN-Setup.exe"),
        ("support", "@kanki_support"),
    ] {
        db.set(k, v);
    }
    server(&bot);
    let c = 7551;
    meet(&bot, c, "Mina");
    for (tier, v2, wg, code) in [
        ("basic", true, false, false),
        ("pro", false, true, false),
        ("vip", false, false, true),
    ] {
        let u = account(&bot, c, tier, "");
        assert_eq!((u.shows_v2(), u.shows_wg(), u.shows_code()), (v2, wg, code));
        let (t, kb) = bot.delivery("✅ <b>خرید</b>", &u, "P");
        tg_html_ok(&t).unwrap_or_else(|e| panic!("{}: {}", e, t));
        let link = crate::api::account_link(&bot.app, &u);
        let all: Vec<String> = kb["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|r| r.as_array().unwrap().iter().map(does))
            .collect();
        let given = |x: &str| all.iter().any(|b| b.contains(x));
        // the value to copy stands alone in its <code>, isolated from the Persian around it
        let isolated = |x: &str| t.contains(&format!("\u{2066}<code>{}</code>\u{2069}", x));
        assert_eq!(
            (
                t.contains("🔗 <b>لینک اشتراک</b>"),
                given(&format!("copy:{}", link))
            ),
            (v2, v2)
        );
        assert_eq!(
            (
                t.contains("صفحه‌ی کانفیگ‌ها"),
                given(&format!("amz:{}", u.id))
            ),
            (wg, wg)
        );
        assert_eq!(
            (
                isolated(&u.sub_code()),
                given(&format!("copy:{}", u.sub_code()))
            ),
            (code, code)
        );
        assert_eq!(
            (
                isolated(&link),
                given("kanki.apk") && given("KankiVPN-Setup.exe")
            ),
            (!code, code)
        );
        // the device chooser, but for the app: that has only its own two downloads
        assert_eq!(given(&format!("hw:{}:i", u.id)), !code);
        assert!(given("https://sub.example.com/tg/") && given("https://t.me/kanki_support"));
        // a link never shows the code
        assert!(!all
            .iter()
            .any(|b| b.contains("/sub/") && b.contains(&u.code)));
        // the devices: as many as were sold, and no limit while it is switched off for everyone
        assert!(bot
            .account_text(&u)
            .contains(&format!("0/{}\u{2069}", u.max_conn)));
        db.set("conn_limit_on", "0");
        assert!(bot.account_text(&u).contains("0/∞\u{2069}"));
        db.set("conn_limit_on", "1");
        let page = bot.account_text(&u);
        assert_eq!(
            (page.contains("لینک اشتراک"), page.contains(&u.sub_code())),
            (v2, code),
            "{}",
            page
        );
        for (what, ok) in [
            ("v", v2),
            ("w", wg),
            ("a", wg),
            ("amz", wg),
            ("l", false),
            ("h", false),
        ] {
            assert_eq!(delivers(&u, what, false), ok, "{} {}", tier, what);
        }
    }
    // a button typed for another tier is refused; a stopped account gets nothing, its owner may still fetch it
    let [basic, pro, vip] = [0, 1, 2].map(|i| accounts(&bot, c)[i].0);
    let links = |id: i64| crate::api::v2_links(&bot.app, &db.user(id).unwrap()).len();
    assert_eq!(
        (links(basic), links(pro)),
        (1, 0),
        "no V2Ray link for an Amnezia account, whatever asks for it"
    );
    tap_id(&bot, c, &format!("cfg:{}:v", vip), "qv").await;
    assert!(answers(&log, "qv")[0].contains("جزو سرویس شما نیست"));
    tap(&bot, c, &format!("cfg:{}:v", basic)).await;
    assert!(last(&log, c).contains("🔗 لینک اشتراک"));
    db.exec("UPDATE users SET enabled=0 WHERE id=?1", &[&basic])
        .unwrap();
    tap_id(&bot, c, &format!("cfg:{}:v", basic), "off").await;
    assert!(answers(&log, "off")[0].contains("فعال نیست"));
    let off = db.user(basic).unwrap();
    assert!(delivers(&off, "v", true) && !delivers(&off, "w", true));
    // somebody else's account gives nothing
    let n = log.lock().unwrap().len();
    for d in ["cfg", "hw", "amz", "acc"] {
        tap(&bot, 4242, &format!("{}:{}:v", d, vip)).await;
    }
    assert!(log.lock().unwrap()[n..]
        .iter()
        .all(|x| x.0 == "answerCallbackQuery"));
}

/// The connection guide: the device, the apps of the tier (the recommended first), then where to get one and its steps
#[tokio::test]
async fn the_guide_by_device_and_app() {
    let (bot, log) = bot().await;
    let db = bot.db();
    db.set("app_link", "https://example.com/kanki.apk");
    server(&bot);
    let c = 7501;
    meet(&bot, c, "Reza");
    let [basic, pro, vip] = ["basic", "pro", "vip"].map(|t| account(&bot, c, t, ""));
    for (u, os, want) in [
        (&basic, "a", vec!["v"]),
        (&basic, "i", vec!["v"]),
        (&pro, "a", vec!["z"]),
        (&vip, "a", vec!["k"]),
        (&vip, "w", vec![]),
        (&vip, "i", vec![]),
    ] {
        assert_eq!(bot.how_apps(u, os), want, "{:?} {}", u.tier(), os);
    }
    // V2Ray on Android: the newest v2rayNG from the panel's own address, the link and its steps
    tap(&bot, c, &format!("hw:{}:a:v", basic.id)).await;
    let t = last(&log, c);
    assert!(t.contains("🚀 v2rayNG") && t.contains(&crate::api::account_link(&bot.app, &basic)));
    assert!(has(&log, c, "https://fi.example.com/dl/v2rayng-apk"));
    // AmneziaVPN: the store, then its backup file
    tap(&bot, c, &format!("hw:{}:a:z", pro.id)).await;
    assert!(last(&log, c).contains("4️⃣") && has(&log, c, AMNEZIA_PLAY));
    assert!(log.lock().unwrap().iter().any(|x| x.0 == "sendDocument"));
    // the Kanki app: its download and the login code
    tap(&bot, c, &format!("hw:{}:a:k", vip.id)).await;
    assert!(
        last(&log, c).contains(&vip.sub_code()) && has(&log, c, "https://example.com/kanki.apk")
    );
    tap_id(&bot, c, &format!("hw:{}:i:g", vip.id), "qg").await;
    assert!(answers(&log, "qg")[0].contains("برای سرویس شما نیست"));
    // a tutorial the owner pinned to «Kanki · Android» comes with it, until it is unpinned
    bot.save_guides(&[
        json!({"id": 1, "title": "Kanki", "kind": "text", "file": "", "caption": "ویدیوی کانکی"}),
    ]);
    for shown in [true, false] {
        tap(&bot, ADMIN, "v:pin:1:k:a").await;
        tap(&bot, c, &format!("hw:{}:a:k", vip.id)).await;
        assert_eq!(last(&log, c) == "ویدیوی کانکی", shown);
    }
}

/// The locations of a tier are the exits of the servers tagged for it that can run it (never an Iran entry or a server that
/// is off)
#[tokio::test]
async fn a_tier_names_its_locations() {
    let (bot, _log) = bot().await;
    let db = bot.db();
    let shown = |svc: &str| {
        let t = tier_head(&bot.app, svc);
        t.split("📍 لوکیشن‌ها:\n\u{200F}")
            .nth(1)
            .unwrap_or("")
            .to_string()
    };
    assert_eq!(["basic", "pro", "vip"].map(shown), ["", "", ""]);
    let info = r#"{"awg_pub":"YXdncHViYXdncHViYXdncHViYXdncHViYXdncHViYXc=","awg_port":"51821","hy2_port":"8443"}"#;
    db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online,role,allowed_tiers,enabled) VALUES
        ('de','DE','https://x','198.51.100.8','t','custom',?1,1,'hybrid','basic,pro,vip',1),
        ('nl','NL','https://y','198.51.100.9','t','custom',?1,1,'antifilter','basic,pro,vip',1),
        ('se','SE','https://z','198.51.100.10','t','custom',?1,1,'gaming','vip',1),
        ('ir','IR','https://w','198.51.100.11','t','custom',?1,1,'iran','basic,pro,vip',1),
        ('fi','FI','https://v','198.51.100.12','t','custom',?1,1,'hybrid','basic,pro,vip',0)", &[&info]).unwrap();
    let geo = json!({"de": {"cc": "DE"}, "nl": {"cc": "NL"}, "se": {"cc": "SE"}, "ir": {"cc": "IR"}, "fi": {"cc": "FI"}});
    db.set("exit_geo", &geo.to_string());
    let (de, nl, se) = ("🇩🇪 آلمان", "🇳🇱 هلند", "🇸🇪 سوئد");
    let line = |v: &[&str]| v.join("   ·   ");
    assert_eq!(shown("basic"), line(&[de, nl]));
    assert_eq!(shown("pro"), line(&[de]));
    assert_eq!(shown("vip"), line(&[de, nl, se]));
}

/// A V2Ray account half way through goes up to Kanki VPN: the credit is counted here, the invoice shows it, the approval
/// gives the same account a fresh full period; a second approval or a forged plan changes nothing
#[tokio::test]
async fn a_mid_cycle_upgrade_is_priced_here_and_paid_once() {
    let (bot, log) = bot().await;
    let db = bot.db();
    crate::shop::curated_once(db);
    let c = 7821;
    meet(&bot, c, "Mina");
    let plan_of = |svc: &str, gb: f64| -> i64 {
        let all = bot.plans(true);
        all.iter()
            .find(|(p, _)| p.service == svc && p.gb == gb)
            .unwrap()
            .0
            .id
    };
    let (basic30, vip50, pro40) = (
        plan_of("basic", 30.0),
        plan_of("vip", 50.0),
        plan_of("pro", 40.0),
    );
    // paid 90,000 for 30 GB and 30 days; 15 of each are left
    let first = order(&bot, c, basic30, "new", 0, "done");
    db.exec(
        "UPDATE orders SET amount='90000', created=?1 WHERE id=?2",
        &[&(now() - 15 * 86_400), &first],
    )
    .unwrap();
    let v = account(&bot, c, "basic", &format!("order #{}", first));
    db.exec(
        "UPDATE users SET limit_gb=30, used_bytes=?1, expires_at=?2 WHERE id=?3",
        &[&(15i64 << 30), &(now() + 15 * 86_400 + 60), &v.id],
    )
    .unwrap();
    let made = || db.count("SELECT COUNT(*) FROM plans WHERE category LIKE 'upgrade:%'");
    let up = |p: i64| format!("upq:{}:{}", v.id, p);
    // another customer's tap, or a plan of its own tier: refused, nothing made
    tap(&bot, 7822, &format!("upg:{}", v.id)).await;
    tap(&bot, 7822, &up(vip50)).await;
    tap_id(&bot, c, &up(basic30), "own").await;
    assert!(answers(&log, "own")[0].contains("ارائه نمی‌شود") && made() == 0);
    // the menu: every higher plan with what is paid for it
    tap(&bot, c, &format!("acc:{}", v.id)).await;
    assert!(has(&log, c, &format!("upg:{}", v.id)));
    tap(&bot, c, &format!("upg:{}", v.id)).await;
    let price = |p: i64| {
        buttons(&log, c)
            .into_iter()
            .find(|b| b.1 == up(p))
            .map(|b| b.0)
    };
    assert!(
        price(vip50).unwrap().ends_with("| 155,000 ت")
            && price(pro40).unwrap().ends_with("| 105,000 ت")
    );
    assert_eq!(
        buttons(&log, c)
            .iter()
            .filter(|b| b.1.starts_with("upq:"))
            .count(),
        8
    );
    // the invoice: the price, the credit, what is paid; no code on top
    tap(&bot, c, &up(vip50)).await;
    let t = plain(&last(&log, c));
    for x in [
        "فاکتور ارتقا",
        "قیمت پلن: <b>190,000 تومان</b>",
        "<b>-35,000 تومان</b>",
        "قابل پرداخت: <b>155,000 تومان</b>",
        "دوره و حجم از نو",
    ] {
        assert!(t.contains(x), "{}: {}", x, t);
    }
    assert!(!has(&log, c, "disc"));
    tap(&bot, c, "pay:card").await;
    receipt(&bot, c).await;
    let o = last_order(&bot, c);
    assert_eq!(
        (o.kind.as_str(), o.target, o.amount),
        ("upgrade", v.id, 155_000)
    );
    tap(&bot, ADMIN, &format!("ap:{}", o.id)).await;
    let u = db.user(v.id).unwrap();
    assert_eq!(
        (db.users_of_tg(c).len(), &u.code, u.tier()),
        (1, &v.code, Tier::Vip)
    );
    assert_eq!(
        (u.protocols.as_str(), u.limit_gb, u.used_bytes),
        ("xray,hy2,awg,wg", 50.0, 0)
    );
    assert!(
        (u.expires_at - now() - 30 * 86_400).abs() < 120,
        "a fresh period, not 15 + 30 days"
    );
    assert!(
        last(&log, c).contains("ارتقای شما انجام شد") && last(&log, c).contains("کد ورود اپلیکیشن")
    );
    tap(&bot, ADMIN, &format!("ap:{}", o.id)).await;
    let again = db.user(v.id).unwrap();
    assert_eq!(
        (again.expires_at, again.limit_gb),
        (u.expires_at, u.limit_gb)
    );
    // nothing above it
    assert!(crate::upgrade::quotes(db, &u, now()).is_err());
    assert!(!bot.acct_kb(&u, vec![]).to_string().contains("upg:"));
}

/// A purchase is one page: each step takes the place of the last, what was typed goes, and a message that delivered
/// something is never removed or overwritten
#[tokio::test]
async fn a_purchase_reads_as_one_page_and_a_delivery_stays() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let c = 8101;
    meet(&bot, c, "Sara");
    let p = plan(&bot, "vip", 20.0, 100_000);
    db.exec(
        "INSERT INTO discounts(code,percent,uses_left) VALUES('OFF20',20,5)",
        &[],
    )
    .unwrap();
    let gone = || -> Vec<i64> {
        let l = log.lock().unwrap();
        let mine = l
            .iter()
            .filter(|(m, v)| m == "deleteMessage" && v["chat_id"] == c);
        mine.filter_map(|(_, v)| v["message_id"].as_i64()).collect()
    };
    let on = |text: &str, data: &str| json!({"id": "a", "from": {"id": c, "first_name": "Sara"}, "data": data, "message": {"message_id": 7, "chat": {"id": c}, "text": text}});
    let typed = |mid: i64, text: &str| json!({"message_id": mid, "from": {"id": c, "first_name": "Sara"}, "chat": {"id": c}, "text": text});
    // /start goes, the menu (message 7 of the fake Telegram) is the one page; the steps are edited into it
    bot.on_message(&typed(40, "/start")).await;
    assert!(gone().contains(&40));
    let sent = count(&log, "sendMessage", c);
    bot.on_callback(&on("menu", "buy")).await;
    bot.on_callback(&on("plans", &format!("pl:{}:0", p))).await;
    bot.on_callback(&on("plan", "disc")).await;
    assert_eq!(count(&log, "sendMessage", c), sent);
    bot.on_message(&typed(41, "off20")).await;
    assert!(gone().contains(&41) && last(&log, c).contains("80,000 تومان"));
    // delivered: the payment page goes, the delivery stays, also when the menu is opened from under it
    let before = gone().len();
    bot.fulfill(order(&bot, c, p, "new", 0, "approved")).await;
    assert!(gone().len() > before);
    let t = last(&log, c);
    assert!(t.contains("خرید شما") && t.contains("کد ورود"), "{}", t);
    let (n, sent) = (gone().len(), count(&log, "sendMessage", c));
    bot.on_callback(&on(&t, "home")).await;
    assert_eq!((gone().len(), count(&log, "sendMessage", c)), (n, sent + 1));
    // the same under a link and under a file; a plain menu is edited in place
    bot.on_callback(&on("🔗 https://panel.example.com/sub/abc/v2", "home"))
        .await;
    bot.on_callback(&json!({"id": "f", "from": {"id": c}, "data": "home", "message": {"message_id": 56, "chat": {"id": c}, "document": {"file_id": "x"}}})).await;
    assert_eq!(count(&log, "sendMessage", c), sent + 3);
    bot.on_callback(&on("از منوی زیر", "home")).await;
    assert_eq!(count(&log, "sendMessage", c), sent + 3);
}

/// The update of an installed panel (its real tables, with what 4.2 had written in them): the accounts, the sales and a
/// receipt that waited come along and go on; what was taken out is gone, and a second start changes nothing
#[tokio::test]
async fn an_installed_panel_goes_on_after_the_update() {
    let old = |file: &std::path::Path| {
        let c = rusqlite::Connection::open(file).unwrap();
        c.execute_batch(include_str!("../../../core/db/layout_4_2_1.sql"))
            .unwrap();
        c.execute_batch(
            "INSERT INTO users(id,username,code,protocols,limit_gb,expires_at,max_conn,enabled,notes,tg_id) VALUES(1,'sara','1234567890123456','xray,hy2',30,4102444800,1,1,'order #1',501);
             INSERT INTO bot_users(tg_id,name,uname,cfg_name) VALUES(501,'Sara','sara','sara'),(502,'Ali','ali','ali');
             INSERT INTO plans(id,name,days,gb,toman,usd,conns,active,category,style,service) VALUES(5,'30',30,30,90000,4.5,1,1,'x','danger','basic'),(6,'50',30,50,190000,9,1,1,'','','vip');
             INSERT INTO orders(id,tg_id,plan_id,kind,target,method,amount,status,ref,discount,created,deal,bonus,pct) VALUES
                (1,501,5,'new',0,'card','90000','done','','',1,'',0,0),
                (2,502,6,'new',0,'card','152000','pending','','OLD20',strftime('%s','now'),'code:OLD20',0,20),
                (3,501,5,'renew',1,'np','4.5','waiting','1','',strftime('%s','now'),'camp:1',1,25);
             INSERT INTO discounts(code,percent,uses_left,min_toman) VALUES('OLD20',20,3,50000);
             INSERT INTO campaigns(occasion,title,kind,starts,ends,created) VALUES('yalda','x','discount',1,2,1);
             INSERT INTO app_orders(public_id,plan_id,target,toman,ton_nano,memo,wallet,status,tx_hash,created,user_id) VALUES('a',5,1,90000,'2500','KANKI-A-1','w','paid','ff',1000,1);
             INSERT INTO settings(k,v) VALUES('mig_400_cores','1'),('mig_400_settings','1'),('mig_3581_services','1'),('plan_names_v382','1'),('sales_on','1'),('card_on','1'),('card_number','6037000011112222'),('np_key','x'),('ch_on','1'),('api_key','h:x'),('btn_buy','🛒 خرید');",
        )
        .unwrap();
    };
    let app = crate::test_app_on(&[], old);
    let (api, log) = fake_telegram().await;
    let bot = bot_at(app.clone(), &api, "TEST");
    let db = bot.db();
    let u = db.user(1).unwrap();
    assert_eq!(
        (u.username.as_str(), u.limit_gb, u.tier()),
        ("sara", 30.0, Tier::Basic)
    );
    // what the app had sold is in the books like any other sale
    let r = revenue(db);
    assert_eq!((r.count, r.card, r.ton), (2, 90_000, 90_000));
    assert_eq!(
        ["np_key", "ch_on", "api_key"].map(|k| db.get(k)),
        ["", "", ""]
    );
    assert_eq!(bot.bt("buy"), "🛒 خرید");
    let gone = db.count("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('app_orders','app_trials','app_intents','campaigns','campaign_gifts','claims','gift_nonces')");
    assert_eq!(gone, 0);
    // the receipt that waited is approved here, with its code; until then its customer buys nothing
    assert!(bot.in_review(502));
    tap(&bot, ADMIN, "ap:2").await;
    assert_eq!(
        (status(&bot, 2).as_str(), db.users_of_tg(502)[0].limit_gb),
        ("done", 50.0)
    );
    assert_eq!(
        db.count("SELECT uses_left FROM discounts WHERE code='OLD20'"),
        2
    );
    // everything goes on: a renewal and a new purchase with a new code
    let o = by_card(&bot, 501, 5, 1).await;
    tap(&bot, ADMIN, &format!("ap:{}", o)).await;
    assert_eq!(db.user(1).unwrap().limit_gb, 60.0);
    assert!(last(&log, 501).contains("تمدید شما انجام شد"));
    tap(&bot, 502, "buy").await;
    assert!(has(&log, 502, "psv:0:vip"));
    // the older version can be put back: the columns it writes are still there
    db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created,src,bonus) VALUES(1,5,'new',0,'card','1','waiting','','',1,'',0)", &[]).unwrap();
    let file = format!("{}/kanki.db", app.data_dir());
    let all = |db: &crate::db::Db| {
        ["users", "orders", "plans", "discounts", "settings"]
            .map(|t| db.count(&format!("SELECT COUNT(*) FROM {}", t)))
    };
    let was = all(db);
    assert_eq!(all(&crate::db::Db::open(&file)), was);
    // the database as it was before the update is kept aside, whole
    let c = rusqlite::Connection::open(crate::db::before_lean(&file)).unwrap();
    let kept: i64 = c.query_row("SELECT (SELECT COUNT(*) FROM campaigns)+(SELECT COUNT(*) FROM app_orders)+(SELECT COUNT(*) FROM orders)", [], |r| r.get(0)).unwrap();
    assert_eq!(kept, 5);
}
