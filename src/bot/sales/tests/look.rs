//! How it reads: Persian right to left with Latin names and numbers in their own direction, one colour a row, valid HTML
use super::*;

#[test]
fn the_html_check_refuses_what_telegram_refuses() {
    assert!(
        tg_html_ok("<b>a</b> &amp; <blockquote expandable>x <code>y</code></blockquote>").is_ok()
    );
    for bad in [
        "<blockquote><pre>x</pre></blockquote>",
        "<b>x",
        "<b><i>x</b></i>",
        "a & b",
        "<code><b>x</b></code>",
        "<div>x</div>",
        "<blockquote collapsed>x</blockquote>",
        "<blockquote><blockquote>x</blockquote></blockquote>",
        "1 > 0",
    ] {
        assert!(tg_html_ok(bad).is_err(), "{}", bad);
    }
    // a name or a link with HTML in it is escaped before it is sent
    assert!(tg_html_ok(&format!("<b>{}</b>", esc("<x> & \"y\""))).is_ok());
}

#[test]
fn units_digits_and_copies() {
    assert_eq!(
        [gb_fa(50.0), gb_fa(12.194), gb_fa(0.0)],
        ["50 گیگ", "12.19 گیگ", "0 گیگ"]
    );
    assert_eq!(
        (mb(38_200_000).as_str(), fa_price(125_000).as_str()),
        ("38.2 مگابایت", "125,000 ت")
    );
    assert_eq!(pct_fa(15), "\u{2066}15%\u{2069}");
    assert_eq!(
        fa_digits("V2Ray · ۲۰ گیگ · x86 · ۱۲٫۵"),
        "V2Ray · 20 گیگ · x86 · 12.5"
    );
    for (t, one) in [
        ("🌐 🎛️ ساخت پلن دلخواه", "🎛️ ساخت پلن دلخواه"),
        ("🌐 💎 فروشگاه ↗", "💎 فروشگاه"),
        ("🟢 sara · 👑", "🟢 sara · 👑"),
        ("1️⃣ نصب", "1️⃣ نصب"),
    ] {
        assert_eq!(one_icon(t), one);
    }
    assert_eq!(card_digits(" 6037-9918 1234 5678 "), "6037991812345678");
    assert_eq!(card_digits("IR12 0000 0000"), "IR12 0000 0000");
    // a copy button longer than Telegram allows is left out, never cut; no row is empty
    let kb = ik(vec![
        vec![b("📋 کپی", &format!("copy:{}", "x".repeat(COPY_MAX + 1)))],
        vec![b("📋 کپی", "copy:abc")],
    ]);
    assert_eq!(
        kb,
        json!({"inline_keyboard": [[{"text": "📋 کپی", "copy_text": {"text": "abc"}}]]})
    );
}

#[test]
fn persian_lines_start_right_to_left_and_nothing_else_changes() {
    let t = "1️⃣ v2rayNG رو نصب کنید.\n<code>https://x.test/sub/h/ab</code>\n\n<pre>کد\nخط دوم</pre>\nline only\n\u{200F}قبلاً";
    let r = rtl_lines(t);
    let lines: Vec<&str> = r.split('\n').collect();
    let want = [
        "\u{200F}1️⃣ v2rayNG رو نصب کنید.",
        "<code>https://x.test/sub/h/ab</code>",
        "",
        "<pre>کد",
        "خط دوم</pre>",
        "line only",
        "\u{200F}قبلاً",
    ];
    assert_eq!(lines, want);
    // the mark goes before a tag, but inside a box that opens the line
    assert!(rtl_lines("کد: <code>kanki-1-123</code>").starts_with('\u{200F}'));
    let boxed = rtl_lines("📥 <b>فایل</b>\n<blockquote expandable>📱 متن</blockquote>");
    assert!(boxed.contains("<blockquote expandable>\u{200F}📱") && tg_html_ok(&boxed).is_ok());
    // a plain-text call, and a message too long with the marks, go as they are
    let mut call = json!({"text": "سلام"});
    rtl_body(&mut call);
    assert_eq!(call["text"], "سلام");
    let long = "س\n".repeat(2048);
    let mut big = json!({"text": long.clone(), "parse_mode": "HTML"});
    rtl_body(&mut big);
    assert_eq!(big["text"].as_str(), Some(long.as_str()));
}

/// A server on sale in country `cc`
fn serve_in(bot: &Bot, id: &str, cc: &str) {
    let db = bot.db();
    let info = r#"{"awg_pub":"YXdncHViYXdncHViYXdncHViYXdncHViYXdncHViYXc=","awg_port":"51821","hy2_port":"8443"}"#;
    db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online,role,allowed_tiers,enabled) VALUES(?1,?1,'https://x','198.51.100.8','t','custom',?2,1,'hybrid','basic,pro,vip',1)", &[&id, &info])
        .unwrap();
    let mut geo: Value = serde_json::from_str(&db.get("exit_geo")).unwrap_or_else(|_| json!({}));
    geo[id] = json!({ "cc": cc });
    db.set("exit_geo", &geo.to_string());
}

/// The menu: blocks of one colour from the top, the owner's row under it; a hidden button leaves no gap; the welcome says
/// the brand
#[tokio::test]
async fn the_main_menu_and_its_welcome() {
    let (bot, log) = bot().await;
    let db = bot.db();
    let c = 7801;
    // the welcome names the countries served now, and nothing in their place while there is no server
    say(&bot, c, "/start").await;
    let welcome = plain(&last(&log, c));
    assert!(welcome.starts_with("⚡ <b>به Kanki VPN خوش آمدید</b>"));
    assert!(welcome.contains("<b>سرورهای اختصاصی و خلوت</b>\n") && !welcome.contains('{'));
    for (id, cc) in [("n1", "NL"), ("n2", "SE"), ("n3", "TR"), ("n4", "NL")] {
        serve_in(&bot, id, cc);
    }
    db.set("sub_base", "https://sub.example.com");
    say(&bot, c, "/start").await;
    assert!(plain(&last(&log, c)).contains("<b>سرورهای اختصاصی و خلوت</b> در هلند، سوئد و ترکیه\n"));
    assert!(
        last_msg(&log, c)["_rlm"].as_u64().unwrap() >= 4,
        "every Persian line starts right to left"
    );
    let rows = || -> Vec<Vec<(String, String)>> {
        let word = |b: &Value, k: &str| b[k].as_str().unwrap_or("").to_string();
        last_kb(&log, c)
            .iter()
            .map(|r| {
                r.iter()
                    .map(|b| (plain(&word(b, "text")), word(b, "style")))
                    .collect()
            })
            .collect()
    };
    let row = |colour: &str, texts: &[&str]| -> Vec<(String, String)> {
        texts
            .iter()
            .map(|t| (t.to_string(), colour.to_string()))
            .collect()
    };
    let whole = vec![
        row(GREEN, &["⚡ خرید اشتراک جدید"]),
        row(GREEN, &["🎁 دریافت تست رایگان", "👤 سرویس‌های من و تمدید"]),
        row(
            BLUE,
            &["📚 مرکز آموزش و دانلود اپ‌ها", "💎 دعوت دوستان (حجم رایگان)"],
        ),
        row(BLUE, &["✨ پنل گرافیکی (My Kanki)", "🎧 پشتیبانی آنلاین"]),
    ];
    assert_eq!(rows(), whole);
    // a hidden button and a mini app Telegram would not open leave their row to the other one
    db.set("hide_guide", "1");
    db.set("sub_base", "http://sub.example.com");
    db.set("brand_name", "Nova");
    tap(&bot, c, "home").await;
    assert!(plain(&last(&log, c)).starts_with("⚡ <b>به Nova خوش آمدید</b>"));
    assert_eq!(rows()[2], row(BLUE, &["💎 دعوت دوستان (حجم رایگان)"]));
    assert_eq!(rows()[3], row(BLUE, &["🎧 پشتیبانی آنلاین"]));
    say(&bot, ADMIN, "/start").await;
    assert_eq!(
        last_kb(&log, ADMIN).last().unwrap()[0]["text"],
        "⚙️ پنل مدیریت"
    );
}

/// An owner's text with Persian digits reaches people with English ones, and a message without buttons has no keyboard
#[tokio::test]
async fn what_is_sent_has_english_digits_and_no_empty_keyboard() {
    let (bot, log) = bot().await;
    let kb = ik(vec![vec![b("۵۰ گیگ | ۷۵,۰۰۰ ت", "buy")]]);
    bot.send(5, "تخفیف ۲۰٪ تا ۱۴۰۵/۰۹/۰۵ برای ۱۲٫۵ گیگ", Some(kb))
        .await;
    assert_eq!(last(&log, 5), "تخفیف 20٪ تا 1405/09/05 برای 12.5 گیگ");
    assert_eq!(last_kb(&log, 5)[0][0]["text"], "50 گیگ | 75,000 ت");
    bot.send(5, "سلام", None).await;
    assert!(last_msg(&log, 5).get("reply_markup").is_none());
}

/// A button gets the owner's premium emoji only when Telegram takes it, and only in a row where every button has one
#[tokio::test]
async fn a_button_gets_its_premium_emoji() {
    let (bot, log) = bot().await;
    const ID: &str = "5368324170671202286";
    let premium = |text: &str, at: usize| {
        json!({"from": {"id": ADMIN, "first_name": "Admin"}, "chat": {"id": ADMIN}, "text": text,
        "entities": [{"type": "custom_emoji", "offset": at, "length": 2, "custom_emoji_id": ID}]})
    };
    let c = 7701;
    let menu_has = || {
        log.lock()
            .unwrap()
            .iter()
            .any(|(_, v)| v["chat_id"] == c && v.to_string().contains(ID))
    };
    tap(&bot, ADMIN, "bic:my").await;
    bot.on_message(&premium("🔥", 0)).await;
    assert_eq!(crate::buttons::icons(bot.db())["my"], ID);
    say(&bot, c, "/start").await;
    assert!(
        !menu_has(),
        "beside «trial» without one, the row keeps its plain emoji"
    );
    crate::buttons::set_icon(bot.db(), "trial", Some("5368324170671202287"));
    say(&bot, c, "/start").await;
    let kb = last_kb(&log, c);
    assert_eq!(
        (&kb[1][1]["icon_custom_emoji_id"], &kb[1][1]["text"]),
        (&json!(ID), &json!("سرویس‌های من و تمدید"))
    );
    crate::buttons::set_icon(bot.db(), "trial", None);
    // a plain emoji is refused; a message's text keeps its premium one
    tap(&bot, ADMIN, "bic:trial").await;
    say(&bot, ADMIN, "🔥").await;
    assert!(
        last(&log, ADMIN).contains("پریمیوم نیست")
            && !crate::buttons::icons(bot.db()).contains_key("trial")
    );
    tap(&bot, ADMIN, "set:welcome").await;
    bot.on_message(&premium("سلام 🔥", 5)).await;
    assert_eq!(
        bot.db().get("welcome"),
        format!("سلام <tg-emoji emoji-id=\"{}\">🔥</tg-emoji>", ID)
    );
    // Telegram refuses them (the owner's Premium ended): the message still goes, with the plain buttons
    let seen: Log = Default::default();
    let s2 = seen.clone();
    let refuses = axum::Router::new().route("/:bot/:method", axum::routing::post(move |body: String| {
        let icon = body.contains("icon_custom_emoji_id");
        s2.lock().unwrap().push((String::new(), serde_json::from_str(&body).unwrap_or_default()));
        async move {
            axum::Json(if icon { json!({"ok": false, "error_code": 400, "description": "Bad Request: custom emoji can't be used by the bot"}) } else { json!({"ok": true, "result": {"message_id": 7}}) })
        }
    }));
    let b2 = bot_at(bot.app.clone(), &serve(refuses).await, "T");
    let kb = ik(vec![vec![b(&b2.bt("my"), "my")]]);
    assert!(b2.send(c, "menu", Some(kb)).await.is_some());
    let sent = seen.lock().unwrap().clone();
    assert_eq!(
        (
            sent.len(),
            &sent[1].1["reply_markup"]["inline_keyboard"][0][0]["text"]
        ),
        (2, &json!("👤 سرویس‌های من و تمدید"))
    );
    assert!(
        !b2.try_icon(ADMIN, "trial", ID).await
            && !crate::buttons::icons(bot.db()).contains_key("trial")
    );
}

/// The storefront never shows a core's name or a coloured ball, and isolates every Latin name
#[test]
fn the_storefront_reads_clean() {
    for t in std::iter::once(BUY_HEAD).chain(SERVICES.iter().flat_map(|s| [s.1, s.2])) {
        for bad in [
            "🔵",
            "🟣",
            "🟡",
            "Hysteria2",
            "AWG",
            "Basic",
            "BASIC",
            "PRO",
        ] {
            assert!(!t.contains(bad), "{:?} in {:?}", bad, t);
        }
        let n = |c: char| t.matches(c).count();
        assert_eq!(n('\u{2066}'), n('\u{2069}'), "{}", t);
        assert!(!t.chars().any(|c| ('۰'..='۹').contains(&c)), "{}", t);
    }
}
