//! The bot as a customer and the owner see it, for a picture of every page (`scripts/bot_tour.js`)
use super::*;

/// Every message and button of the main ways, written to `TOUR_OUT` (JSON). Run: `TOUR_OUT=/tmp/tour.json cargo test
/// --release bot_tour -- --ignored`
#[tokio::test]
#[ignore]
async fn bot_tour() {
    let (bot, log) = bot().await;
    let db = bot.db();
    for (k, v) in [
        ("sub_base", "https://sub.example.com"),
        ("support", "@kanki_support"),
        ("app_link", "https://example.com/kanki.apk"),
        ("win_link", "https://example.com/KankiVPN-Setup.exe"),
        ("bot_username", "kanki_test_bot"),
        ("stars_on", "1"),
        ("ton_on", "1"),
        (
            "ton_address",
            "UQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqEBI",
        ),
    ] {
        db.set(k, v);
    }
    prices(&bot);
    server(&bot);
    crate::shop::curated_once(db);
    let step = |t: &str| {
        log.lock()
            .unwrap()
            .push(("STEP".into(), json!({ "title": t })))
    };
    let c = 7901;
    meet(&bot, c, "Sara");
    step("/start");
    say(&bot, c, "/start").await;
    step("🎁 تست رایگان");
    tap(&bot, c, "trial").await;
    for (title, data) in [
        ("تست رایگان › Kanki VPN", "try:vip"),
        ("تست رایگان › دوباره", "trial"),
        ("تست رایگان › V2Ray", "try:basic"),
        ("تست رایگان › آمنزیا و وایرگارد", "try:pro"),
        ("تست رایگان › برگشت به Kanki VPN", "try:vip"),
    ] {
        step(title);
        tap(&bot, c, data).await;
    }
    let trial = db.users_of_tg(c).remove(0);
    step("تست رایگان › بیشتر از حجم نوع‌های دیگر مصرف شده");
    db.exec(
        "UPDATE users SET used_bytes=?1 WHERE id=?2",
        &[&(900i64 << 20), &trial.id],
    )
    .unwrap();
    tap(&bot, c, "trial").await;
    let volume = |used: i64, left: i64| {
        db.exec(
            "UPDATE users SET used_bytes=?1, expires_at=?2 WHERE id=?3",
            &[&used, &(now() + left), &trial.id],
        )
        .unwrap()
    };
    step("تست رو به پایان (80٪ حجم)");
    volume((2 << 30) / 100 * 85, 20 * 3600);
    bot.trial_hook().await;
    step("پایان تست");
    volume((2 << 30) / 100 * 85, -5);
    bot.trial_hook().await;
    step("تست، دوباره بعد از پایان");
    tap(&bot, c, "trial").await;
    step("دکمه‌ی تخفیف کانال");
    db.exec(
        "INSERT INTO discounts(code,percent,uses_left,per_user,applies,tiers) VALUES('KANKI20',20,-1,1,'all','vip')",
        &[],
    )
    .unwrap();
    say(&bot, c, "/start off_KANKI20").await;
    step("🛒 خرید اشتراک");
    tap(&bot, c, "buy").await;
    step("👑 Kanki VPN");
    tap(&bot, c, "psv:0:vip").await;
    let pl = buttons(&log, c)
        .into_iter()
        .find(|b| b.1.starts_with("pl:"))
        .unwrap()
        .1;
    step("یک پلن");
    tap(&bot, c, &pl).await;
    step("کد تخفیف TEST15");
    tap(&bot, c, "disc").await;
    say(&bot, c, "TEST15").await;
    step("کارت به کارت");
    tap(&bot, c, "pay:card").await;
    step("رسید");
    receipt(&bot, c).await;
    let o = last_order(&bot, c);
    step("خرید دوباره، پیش از تأیید رسید");
    tap(&bot, c, "buy").await;
    step("تحویل بعد از تأیید");
    tap(&bot, ADMIN, &format!("ap:{}", o.id)).await;
    step("پرداخت با TON");
    tap(&bot, c, &pl).await;
    tap(&bot, c, "pay:ton").await;
    let u = db.users_of_tg(c).remove(0);
    for (tier, title) in [("basic", "تحویل V2Ray"), ("pro", "تحویل آمنزیا و وایرگارد")]
    {
        step(title);
        let a = account(&bot, c, tier, "");
        let (t, kb) = bot.delivery(&bot.tx("txt_bought"), &a, "");
        bot.send(c, &t, Some(kb)).await;
        step(&format!("{} › راهنمای اندروید", title));
        let app = if tier == "basic" { "v" } else { "z" };
        tap(&bot, c, &format!("hw:{}:a:{}", a.id, app)).await;
        step(&format!("{} › صفحه‌ی اشتراک", title));
        tap(&bot, c, &format!("acc:{}", a.id)).await;
        step(&format!("{} › ارتقا", title));
        tap(&bot, c, &format!("upg:{}", a.id)).await;
    }
    for (title, data) in [
        ("راهنمای اتصال › اندروید", format!("hw:{}:a", u.id)),
        ("📦 سرویس‌های من", "my".into()),
        ("🤝 دعوت از دوستان", "ref".into()),
        ("💬 پشتیبانی", "support".into()),
        ("📱 دانلود اپلیکیشن", "app".into()),
    ] {
        step(title);
        tap(&bot, c, &data).await;
    }
    for (title, left) in [
        ("یادآوری تمدید (48 ساعت مانده)", 40 * 3600),
        ("پایان اشتراک", -60),
        ("5 روز بعد (بازگشت مشتری)", -5 * 86_400 - 60),
    ] {
        step(title);
        db.exec("DELETE FROM users WHERE tg_id=?1 AND id<>?2", &[&c, &u.id])
            .unwrap();
        db.exec(
            "UPDATE users SET expires_at=?1 WHERE id=?2",
            &[&(now() + left), &u.id],
        )
        .unwrap();
        bot.retention(now()).await;
    }
    db.exec(
        "UPDATE users SET expires_at=?1 WHERE id=?2",
        &[&(now() + 20 * 86_400), &u.id],
    )
    .unwrap();
    step("مدیر › /start");
    say(&bot, ADMIN, "/start").await;
    for (title, data) in [
        ("مدیر › پنل مدیریت", "adm"),
        ("مدیر › هدیه و کد تخفیف", "a:gift"),
        ("مدیر › هدیه", "g:gift"),
        ("مدیر › هدیه › +5 گیگ", "g:gb:5"),
        ("مدیر › هدیه › پیش‌نمایش", "g:see"),
        ("مدیر › هدیه › انجام", "g:go"),
        ("مدیر › کد تخفیف", "g:code"),
        ("مدیر › کد تخفیف › پیش‌نمایش", "g:see"),
        ("مدیر › سفارش‌ها", "a:orders"),
        ("مدیر › آمار", "a:stats"),
        ("مدیر › پلن‌ها", "a:plans"),
        ("مدیر › پلن دلخواه", "a:price"),
        ("مدیر › پرداخت", "a:pay"),
        ("مدیر › پیام همگانی", "a:say"),
        ("مدیر › تنظیمات", "a:set"),
        ("مدیر › دعوت و وفاداری", "a:ref"),
        ("مدیر › دکمه‌ها", "a:btns"),
        ("مدیر › فایل‌های اپ", "a:apps"),
    ] {
        step(title);
        tap(&bot, ADMIN, data).await;
    }
    db.set("channel", "@kanki_ch");
    for (title, data) in [
        ("مدیر › دکمه‌ی تخفیف کانال", "g:post"),
        ("مدیر › دکمه‌ی تخفیف کانال › پیش‌نمایش", "g:see"),
        ("مدیر › دکمه‌ی تخفیف کانال › فرستادن", "g:go"),
        ("مدیر › تست رایگان", "a:trial"),
        ("مدیر › تست رایگان › Kanki VPN", "tq:vip"),
        ("مدیر › تست رایگان › V2Ray", "tq:basic"),
        ("مدیر › تست رایگان › آمنزیا و وایرگارد", "tq:pro"),
        ("مدیر › تست رایگان › شروع دوباره برای همه", "tq:new"),
        ("مدیر › پیام به‌روزرسانی اشتراک", "a:upd"),
        ("مدیر › پیام به‌روزرسانی › متن", "upd:note"),
    ] {
        step(title);
        tap(&bot, ADMIN, data).await;
    }
    step("مدیر › پیام به‌روزرسانی › متن شما");
    let words = "🔥 سرورها قوی‌تر شدند!\n▫️ سرعت و پایداری آمنزیا بهتر شده است\n▫️ لطفاً همین امروز یک بار اشتراک خود را به‌روز کنید";
    say(&bot, ADMIN, words).await;
    db.set("channel", "");
    for service in ["basic", "pro"] {
        account(&bot, c, service, "order #1");
    }
    step("مدیر › پیام به‌روزرسانی › پیش‌نمایش");
    tap(&bot, ADMIN, "upd:see").await;
    step("پیام به‌روزرسانی، مشتری با سه سرویس");
    tap(&bot, ADMIN, "upd:go:1").await;
    step("مدیر › آمنزیا به‌روز شد");
    db.save_json(
        "awg_news",
        &vec![("DE".to_string(), 1), ("FI".to_string(), 1)],
    );
    bot.tell_awg_news().await;
    step("مدیر › یک اشتراک");
    tap(&bot, ADMIN, &format!("u:inf:{}", u.id)).await;
    let out = std::env::var("TOUR_OUT").unwrap_or_else(|_| "/tmp/bot_tour.json".into());
    let all: Vec<Value> = log
        .lock()
        .unwrap()
        .iter()
        .map(|(m, v)| json!({ "m": m, "v": v }))
        .collect();
    std::fs::write(out, serde_json::to_string(&all).unwrap()).unwrap();
}
