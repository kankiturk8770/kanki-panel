//! How the bot looks: its buttons (text, premium emoji, colour, shown or not) and its messages
use super::*;

impl Bot {
    pub(super) async fn looks_page(&self, chat: i64, mid: i64) {
        let rows = vec![
            vec![b("🔘 دکمه‌ها", "a:btns"), b("📝 متن پیام‌ها", "a:txts")],
            to_menu(),
        ];
        let t = "🎨 <b>دکمه‌ها و متن‌ها</b>\n\n👇 چه چیزی را عوض می‌کنید؟";
        self.edit(chat, mid, t, Some(ik(rows))).await
    }

    /// Every button as customers see it, two a row
    pub(super) async fn buttons_page(&self, chat: i64, mid: i64) {
        let mut rows = grid(
            BTNS.iter()
                .map(|(k, _, _)| {
                    let hidden = MAIN_BTNS.contains(k) && self.db().on(&format!("hide_{}", k));
                    let t = format!("{}{}", if hidden { "🚫 " } else { "" }, self.bt(k));
                    b(&t, &format!("bv:{}", k))
                })
                .collect(),
            2,
        );
        rows.push(vec![b("⬅️ دکمه‌ها و متن‌ها", "a:looks")]);
        let t = "🔘 <b>دکمه‌ها</b>\n\n▫️ 🚫 یعنی پنهان\n\n👇 دکمه را انتخاب کنید:";
        self.edit(chat, mid, t, Some(ik(rows))).await
    }

    pub(super) async fn texts_page(&self, chat: i64, mid: i64) {
        let mut rows: Kb = TEXTS
            .iter()
            .map(|(k, _, title)| vec![b(&format!("📝 {}", title), &format!("tv:{}", k))])
            .collect();
        rows.push(vec![b("⬅️ دکمه‌ها و متن‌ها", "a:looks")]);
        let t = "📝 <b>متن پیام‌ها</b>\n\n👇 پیام را انتخاب کنید:";
        self.edit(chat, mid, t, Some(ik(rows))).await
    }

    /// A tap on a button's or a message's page
    pub(super) async fn look_cb(&self, uid: i64, chat: i64, mid: i64, head: &str, rest: &str) {
        let (k, colour) = rest.split_once(':').unwrap_or((rest, ""));
        if head == "tv" {
            return self.text_page(chat, mid, k).await;
        }
        if !BTNS.iter().any(|x| x.0 == k) {
            return;
        }
        match head {
            "bic" => {
                let t = format!("⭐️ <b>ایموجی پریمیوم برای «{}»</b>\n\n▫️ سازنده‌ی ربات باید تلگرام پریمیوم داشته باشد.\n\n👇 یک ایموجی پریمیوم بفرستید:", esc(&self.bt(k)));
                let back = format!("bv:{}", k);
                return self
                    .ask_page(uid, chat, mid, Wait::Icon(k.into()), &t, &back)
                    .await;
            }
            "bix" => crate::buttons::set_icon(self.db(), k, None),
            "bsc" => {
                let known = ["", GREEN, BLUE, RED, "none"].contains(&colour);
                if let Some(sk) = crate::buttons::style_key(k).filter(|_| known) {
                    self.db().set(&format!("bst_{}", sk), colour);
                }
            }
            // only a main-menu button can be hidden
            "hd" if MAIN_BTNS.contains(&k) => {
                let h = format!("hide_{}", k);
                self.db().set(&h, if self.db().on(&h) { "0" } else { "1" });
            }
            _ => {}
        }
        self.button_page(chat, mid, k).await
    }

    pub(super) async fn icon_typed(&self, uid: i64, chat: i64, k: &str, m: &Value) {
        if let Some((id, _, _)) = crate::buttons::first_custom(m) {
            self.try_icon(chat, k, &id).await;
            return self.button_page(chat, 0, k).await;
        }
        let t = "⚠️ این ایموجی پریمیوم نیست. از پنل ایموجی تلگرام یک ایموجی از پک‌های پریمیوم (با علامت ⭐️) بفرستید.";
        let back = format!("bv:{}", k);
        self.ask_page(uid, chat, 0, Wait::Icon(k.into()), t, &back)
            .await
    }

    /// Sends a sample of button `k` with premium emoji `id` and saves the emoji only when Telegram took it
    pub(super) async fn try_icon(&self, chat: i64, k: &str, id: &str) -> bool {
        if !crate::buttons::valid_id(id) {
            return false;
        }
        let btn = json!({"text": crate::buttons::without_lead_emoji(&self.bt(k)), "callback_data": format!("bv:{}", k), "icon_custom_emoji_id": id});
        let body = json!({"chat_id": chat, "text": "👁 <b>نمونه‌ی دکمه</b> (مشتری همین را می‌بیند):", "parse_mode": "HTML", "reply_markup": {"inline_keyboard": [[btn]]}});
        match self.call_strict("sendMessage", body).await {
            Ok(_) => {
                crate::buttons::set_icon(self.db(), k, Some(id));
                self.send(chat, "✅ ایموجی پریمیوم ذخیره شد.", None).await;
                true
            }
            Err(why) => {
                self.send(chat, &format!("⚠️ <b>تلگرام این ایموجی را قبول نکرد</b>\n\n▫️ دلیل: <code>{}</code>\n▫️ سازنده‌ی ربات باید تلگرام پریمیوم داشته باشد.", esc(&why)), None).await;
                false
            }
        }
    }

    /// One button: its text, its premium emoji, its colour, and whether it is shown
    pub(super) async fn button_page(&self, chat: i64, mid: i64, k: &str) {
        let Some((_, def, place)) = BTNS.iter().find(|t| t.0 == k).cloned() else {
            return;
        };
        let main = MAIN_BTNS.contains(&k);
        let hidden = main && self.db().on(&format!("hide_{}", k));
        let icon = crate::buttons::icons(self.db()).get(k).cloned();
        let sk = crate::buttons::style_key(k);
        let colour = sk.map(|s| match self.style_of(s).as_str() {
            "success" => "🟢 سبز",
            "primary" => "🔵 آبی",
            "danger" => "🔴 قرمز",
            _ => "⚪️ ساده",
        });
        let mut txt = format!("🔘 <b>دکمه</b>\n\n▫️ متن: <b>{}</b>\n▫️ پیش‌فرض: {}\n▫️ جا: {}\n▫️ ایموجی پریمیوم: {}{}",
            esc(&self.bt(k)), esc(def), place,
            if icon.is_some() { "دارد (نمونه‌اش همین دکمه‌ی پایین است)" } else { "ندارد" },
            colour.map(|c| format!("\n🎨 رنگ: {}{}", c, if sk != Some(k) { " (مشترک با دکمه‌های هم‌گروه)" } else { "" })).unwrap_or_default());
        if main {
            txt.push_str(&format!(
                "\nوضعیت: {}",
                if hidden {
                    "🚫 پنهان"
                } else {
                    "👁 نمایش"
                }
            ));
        }
        if k == "guide" || k == "guide_acc" {
            txt.push_str("\n\n⚠️ بدون آموزش، این دکمه دیده نمی‌شود.");
        }
        // the button itself first: with its premium emoji and colour, the same as customers see it
        let mut rows: Kb = vec![vec![b(&self.bt(k), &format!("bv:{}", k))]];
        rows.push(vec![
            b("✏️ متن جدید", &format!("set:btn_{}", k)),
            b("↩️ پیش‌فرض", &format!("rs:btn_{}", k)),
        ]);
        let mut er = vec![b(
            if icon.is_some() {
                "⭐️ عوض کردن ایموجی پریمیوم"
            } else {
                "⭐️ ایموجی پریمیوم"
            },
            &format!("bic:{}", k),
        )];
        if icon.is_some() {
            er.push(b("🗑 حذف ایموجی", &format!("bix:{}", k)));
        }
        rows.push(er);
        if sk.is_some() {
            rows.push(vec![
                b("🟢", &format!("@success@bsc:{}:success", k)),
                b("🔵", &format!("@primary@bsc:{}:primary", k)),
                b("🔴", &format!("@danger@bsc:{}:danger", k)),
                b("⚪️", &format!("bsc:{}:none", k)),
                b("↩️", &format!("bsc:{}:", k)),
            ]);
        }
        if main {
            rows.push(vec![b(
                if hidden {
                    "👁 نمایش بده"
                } else {
                    "🚫 پنهان کن"
                },
                &format!("hd:{}", k),
            )]);
        }
        rows.push(vec![b("⬅️ دکمه‌ها", "a:btns")]);
        self.edit(chat, mid, &txt, Some(ik(rows))).await;
    }

    /// One of the bot's messages
    pub(super) async fn text_page(&self, chat: i64, mid: i64, k: &str) {
        let Some((_, _, title)) = TEXTS.iter().find(|t| t.0 == k).cloned() else {
            return;
        };
        let kb = ik(vec![
            vec![
                b("✏️ متن جدید", &format!("set:{}", k)),
                b("↩️ پیش‌فرض", &format!("rs:{}", k)),
            ],
            vec![b("⬅️ متن پیام‌ها", "a:txts")],
        ]);
        self.edit(chat, mid, &format!("📝 <b>{}</b>\n➖➖➖➖➖\n{}\n➖➖➖➖➖\nمی‌توانید از &lt;b&gt;پررنگ&lt;/b&gt; و &lt;code&gt;کد&lt;/code&gt; هم استفاده کنید.", title, self.tx(k)), Some(kb)).await;
    }
}
