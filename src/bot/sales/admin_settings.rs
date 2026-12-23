//! The settings the owner changes in the chat: what each is called, what it may be, and the page it stands on
use super::*;

/// What a typed setting may be, besides what the panel itself checks (`api::setting_value`)
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// a whole number from 0 to this
    Whole(i64),
    /// anything; «-» empties it
    Free,
}
use Kind::{Free, Whole};

/// (key, its page, its name, what it may be)
const FIELDS: &[(&str, &str, &str, Kind)] = &[
    ("support", "a:set", "پشتیبانی (@آیدی یا لینک)", Free),
    (
        "channel",
        "a:set",
        "کانال (مثل @mychannel): مشتری باید عضو باشد، و کدهای تخفیف آنجا پست می‌شوند",
        Free,
    ),
    ("brand_name", "a:set", "نام برند در پیام‌ها", Free),
    (
        "app_link",
        "a:apps",
        "لینک دانلود اپ اندروید (اگر فایل در ربات نیست)",
        Free,
    ),
    (
        "win_link",
        "a:apps",
        "لینک دانلود اپ ویندوز (اگر فایل در ربات نیست)",
        Free,
    ),
    (
        "upgrade_credit_pct",
        "a:set",
        "درصد اعتبار اشتراک فعلی در ارتقا",
        Whole(100),
    ),
    ("card_number", "a:pay", "شماره کارت", Free),
    ("card_holder", "a:pay", "نام صاحب کارت", Free),
    (
        "ton_address",
        "a:pay",
        "آدرس کیف پول TON (مثل UQ… از Tonkeeper)",
        Free,
    ),
    (
        "toncenter_key",
        "a:pay",
        "کلید toncenter (اختیاری؛ شبکه را سریع‌تر می‌خواند)",
        Free,
    ),
    ("star_usd", "a:pay", "دلارِ هر استارز (پیش‌فرض 0.013)", Free),
    (
        "usd_rate",
        "a:pay",
        "نرخ دستی دلار به تومان (وقتی بازار جواب ندهد)",
        Free,
    ),
    ("trial_mb", "a:trial", "حجم تست (مگابایت)", Whole(10_240)),
    ("trial_hours", "a:trial", "مدت تست (ساعت)", Whole(720)),
    (
        "trial_offer_pct",
        "a:trial",
        "درصد تخفیف بعد از تست",
        Whole(90),
    ),
    (
        "trial_offer_hours",
        "a:trial",
        "اعتبار تخفیف بعد از تست (ساعت)",
        Whole(720),
    ),
    (
        "ref_gb",
        "a:ref",
        "گیگ هدیه با اولین خرید دوست",
        Whole(1000),
    ),
    (
        "ref_days",
        "a:ref",
        "روز هدیه با اولین خرید دوست",
        Whole(365),
    ),
    ("ref_pct", "a:ref", "درصد حجم هر خرید دوست", Whole(100)),
    (
        "ref_new_pct",
        "a:ref",
        "درصد تخفیف خرید اول دوست",
        Whole(90),
    ),
    (
        "renew_bonus_pct",
        "a:ref",
        "درصد حجم هدیه‌ی تمدید به‌موقع",
        Whole(100),
    ),
    ("back_pct", "a:ref", "درصد تخفیف بازگشت مشتری", Whole(90)),
    (
        "back_hours",
        "a:ref",
        "اعتبار تخفیف بازگشت (ساعت)",
        Whole(720),
    ),
];

/// The fields whose value is a secret
const SECRETS: &[&str] = &["toncenter_key"];

/// (key, its page, its name): on or off
const SWITCHES: &[(&str, &str, &str)] = &[
    ("sales_on", "a:set", "فروش"),
    ("warn_on", "a:set", "یادآوری تمدید"),
    ("mini_menu", "a:set", "دکمه‌ی مینی‌اپ"),
    ("trial_on", "a:trial", "تست رایگان"),
    ("card_on", "a:pay", "کارت به کارت"),
    ("ton_on", "a:pay", "TON"),
    ("stars_on", "a:pay", "استارز"),
    ("cp_on", "a:price", "پلن دلخواه"),
    (HY2, "a:set", "Hysteria2 در V2Ray"),
];
/// Not a setting of its own: whether `v2ray_protocols` names Hysteria2 too
const HY2: &str = "v2hy2";

/// A setting the bot's admins may type or empty: the ones above, the bot's texts and its buttons' names. A key comes
/// from a button's data: never another setting of the panel.
fn typed(k: &str) -> bool {
    FIELDS.iter().any(|f| f.0 == k)
        || is_text_key(k)
        || k.strip_prefix("btn_")
            .is_some_and(|x| BTNS.iter().any(|b| b.0 == x))
}

impl Bot {
    fn is_on(&self, k: &str) -> bool {
        if k == HY2 {
            return self.db().get("v2ray_protocols").contains("hy2");
        }
        self.db().on(k)
    }

    /// The button of a switch: «🟢 فروش»
    pub(super) fn switch(&self, k: &str) -> (String, String) {
        let name = SWITCHES.iter().find(|s| s.0 == k).map(|s| s.2).unwrap_or(k);
        let dot = if self.is_on(k) { "🟢" } else { "⚪️" };
        b(&format!("{} {}", dot, name), &format!("tg:{}", k))
    }

    /// `tg:<key>`
    pub(super) async fn switch_tap(&self, uid: i64, chat: i64, mid: i64, k: &str) {
        let Some(s) = SWITCHES.iter().find(|s| s.0 == k) else {
            return;
        };
        let on = !self.is_on(k);
        if k == HY2 {
            let v = if on { "xray,hy2" } else { "xray" };
            self.db().set("v2ray_protocols", v);
        } else {
            self.db().set(k, if on { "1" } else { "0" });
        }
        self.goto(uid, chat, mid, s.1).await
    }

    /// The page behind a button's data («a:pay», «bv:buy», «tv:welcome»)
    async fn goto(&self, uid: i64, chat: i64, mid: i64, to: &str) {
        match to.split_once(':').unwrap_or((to, "")) {
            ("a", page) => self.admin_page(uid, chat, mid, page).await,
            ("bv", k) => self.button_page(chat, mid, k).await,
            (_, k) => self.text_page(chat, mid, k).await,
        }
    }

    fn page_of(&self, k: &str) -> String {
        if let Some(x) = k.strip_prefix("btn_") {
            return format!("bv:{}", x);
        }
        match FIELDS.iter().find(|f| f.0 == k) {
            Some(f) => f.1.into(),
            None => format!("tv:{}", k),
        }
    }

    pub(super) async fn settings_page(&self, chat: i64, mid: i64) {
        let db = self.db();
        let facts = [
            fact("پشتیبانی", &ltr(&or_dash(&db.get("support")))),
            fact("کانال", &ltr(&or_dash(&db.get("channel")))),
            fact("برند", &self.brand()),
        ];
        let rows = vec![
            vec![self.switch("sales_on"), self.switch("warn_on")],
            vec![self.switch("mini_menu"), self.switch(HY2)],
            vec![
                b("✏️ پشتیبانی", "set:support"),
                b("✏️ کانال", "set:channel"),
            ],
            vec![
                b("✏️ نام برند", "set:brand_name"),
                b("✏️ اعتبار ارتقا %", "set:upgrade_credit_pct"),
            ],
            vec![
                b("🎁 تست رایگان", "a:trial"),
                b("🤝 دعوت و وفاداری", "a:ref"),
            ],
            vec![b("📱 فایل‌های اپ", "a:apps")],
            to_menu(),
        ];
        let t = page("⚙️ تنظیمات", &[&facts.join("\n")]);
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }

    pub(super) async fn trial_page(&self, chat: i64, mid: i64) {
        let n = |k: &str| self.db().get(k);
        let facts = [
            fact("حجم", &format!("{} مگابایت", n("trial_mb"))),
            fact("مدت", &format!("{} ساعت", n("trial_hours"))),
            fact(
                "تخفیف بعد از تست",
                &format!(
                    "{}% تا {} ساعت ({})",
                    n("trial_offer_pct"),
                    n("trial_offer_hours"),
                    self.test_code()
                ),
            ),
        ];
        let rows = vec![
            vec![self.switch("trial_on")],
            vec![b("✏️ حجم", "set:trial_mb"), b("✏️ مدت", "set:trial_hours")],
            vec![
                b("✏️ درصد تخفیف", "set:trial_offer_pct"),
                b("✏️ مهلت تخفیف", "set:trial_offer_hours"),
            ],
            vec![b("⬅️ تنظیمات", "a:set")],
        ];
        let t = page("🎁 تست رایگان", &[&facts.join("\n")]);
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }

    pub(super) async fn invite_page(&self, chat: i64, mid: i64) {
        let n = |k: &str| self.db().get(k);
        let facts = [
            fact(
                "اولین خرید دوست",
                &format!("{} گیگ و {} روز", n("ref_gb"), n("ref_days")),
            ),
            fact("هر خرید دوست", &format!("{}% حجم", n("ref_pct"))),
            fact("تخفیف خرید اول دوست", &format!("{}%", n("ref_new_pct"))),
            fact(
                "تمدید به‌موقع",
                &format!("{}% حجم بیشتر", n("renew_bonus_pct")),
            ),
            fact(
                "بازگشت مشتری",
                &format!(
                    "{}% تا {} ساعت ({})",
                    n("back_pct"),
                    n("back_hours"),
                    self.back_code()
                ),
            ),
            "▫️ 0 یعنی خاموش".into(),
        ];
        let rows = vec![
            vec![
                b("✏️ گیگ اولین خرید", "set:ref_gb"),
                b("✏️ روز اولین خرید", "set:ref_days"),
            ],
            vec![
                b("✏️ % هر خرید", "set:ref_pct"),
                b("✏️ % تخفیف دوست", "set:ref_new_pct"),
            ],
            vec![b("✏️ % تمدید به‌موقع", "set:renew_bonus_pct")],
            vec![
                b("✏️ % بازگشت", "set:back_pct"),
                b("✏️ مهلت بازگشت", "set:back_hours"),
            ],
            vec![b("⬅️ تنظیمات", "a:set")],
        ];
        let t = page("🤝 دعوت و وفاداری", &[&facts.join("\n")]);
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }

    /// `set:<key>`: the value now, and the next message is the new one
    pub(super) async fn set_tap(&self, uid: i64, chat: i64, mid: i64, k: &str) {
        if !typed(k) {
            return;
        }
        let (name, now, clear) = if let Some(x) = k.strip_prefix("btn_") {
            ("متن دکمه", self.bt(x), false)
        } else if let Some(t) = TEXTS.iter().find(|t| t.0 == k) {
            (t.2, self.tx(k), false)
        } else {
            let f = FIELDS.iter().find(|f| f.0 == k);
            let free = f.is_some_and(|f| f.3 == Free);
            (f.map(|f| f.2).unwrap_or(k), self.db().get(k), free)
        };
        let end = if clear {
            "👇 مقدار جدید را بفرستید (برای خالی کردن، یک خط تیره -):"
        } else {
            "👇 مقدار جدید را بفرستید:"
        };
        // a secret is never written in the chat again, only its end (to know which one it is)
        let now = if SECRETS.contains(&k) && !now.is_empty() {
            let end: String = now.chars().rev().take(4).collect();
            format!("…{}", end.chars().rev().collect::<String>())
        } else {
            now
        };
        let now = format!("▫️ مقدار فعلی:\n<code>{}</code>", or_dash(&now));
        let t = page(&format!("✏️ {}", name), &[&now, end]);
        self.ask_page(uid, chat, mid, Wait::Set(k.into()), &t, &self.page_of(k))
            .await
    }

    /// `rs:<key>`: a text or a button's name as it was
    pub(super) async fn reset_tap(&self, chat: i64, mid: i64, k: &str) {
        if let Some(x) = k.strip_prefix("btn_").filter(|_| typed(k)) {
            self.db().set(k, "");
            self.button_page(chat, mid, x).await
        } else if is_text_key(k) {
            self.db().set(k, "");
            self.text_page(chat, mid, k).await
        }
    }

    pub(super) async fn set_typed(&self, uid: i64, chat: i64, k: &str, text: &str, m: &Value) {
        if !typed(k) {
            return;
        }
        let to = self.page_of(k);
        let saved = if is_text_key(k) {
            self.save_text(chat, k, text, m).await
        } else if let Some(x) = k.strip_prefix("btn_") {
            self.save_button(chat, x, text, m).await
        } else {
            self.save_field(k, text)
        };
        match saved {
            Ok(()) => {
                self.send(chat, "✅ ذخیره شد", None).await;
                self.goto(uid, chat, 0, &to).await
            }
            Err(e) => {
                let t = format!("⚠️ {}\n\n👇 دوباره بفرستید:", e);
                self.ask_page(uid, chat, 0, Wait::Set(k.into()), &t, &to)
                    .await
            }
        }
    }

    /// A setting of `FIELDS`, checked; Err for the owner
    fn save_field(&self, k: &str, text: &str) -> Result<(), String> {
        if text.is_empty() {
            return Err("یک متن بفرستید.".into());
        }
        let kind = FIELDS.iter().find(|f| f.0 == k).map(|f| f.3);
        let v = match kind {
            Some(Whole(max)) => {
                let n = bounded(text, 0.0, max as f64).filter(|x| x.fract() == 0.0);
                let n = n.ok_or_else(|| format!("یک عدد بین 0 و {} بفرستید.", max))?;
                (n as i64).to_string()
            }
            _ if text == "-" || text == "—" => String::new(),
            _ => text.to_string(),
        };
        if k == "ton_address" && !v.is_empty() && crate::pay::raw_address(&v).is_none() {
            return Err("این آدرس TON درست نیست؛ با UQ یا EQ شروع می‌شود و 48 حرف است.".into());
        }
        let v = crate::api::setting_value(k, &json!(v), &v)
            .map_err(|e| format!("ذخیره نشد: {}", esc(&e)))?;
        self.db().set(k, &v);
        Ok(())
    }

    /// One of the bot's messages: sent as HTML, so Telegram must take it before it is saved
    async fn save_text(&self, chat: i64, k: &str, text: &str, m: &Value) -> Result<(), String> {
        let v = crate::buttons::keep_custom_emoji(text, m);
        let v = v.trim();
        if v.is_empty() {
            return Err("یک متن بفرستید.".into());
        }
        let t = format!("👁 پیش‌نمایش:\n\n{}", v);
        if self.send(chat, &t, None).await.is_none() {
            return Err(
                "تلگرام این متن را قبول نکرد (احتمالاً علامت &lt; یا &gt; یا تگ ناقص دارد).".into(),
            );
        }
        self.db().set(k, v);
        Ok(())
    }

    /// A button's name; a premium emoji in it becomes the button's own
    async fn save_button(&self, chat: i64, k: &str, text: &str, m: &Value) -> Result<(), String> {
        let icon = crate::buttons::first_custom(m);
        let mut v = text.to_string();
        if let Some((_, off, len)) = &icon {
            let u: Vec<u16> = text.encode_utf16().collect();
            if off + len <= u.len() {
                v = String::from_utf16_lossy(&u[..*off])
                    + &String::from_utf16_lossy(&u[off + len..]);
            }
        }
        let v = v.trim();
        if v.is_empty() || v.chars().count() > 60 {
            return Err("متن دکمه از 1 تا 60 حرف باشد.".into());
        }
        self.db().set(&format!("btn_{}", k), v);
        if let Some((id, _, _)) = icon {
            self.try_icon(chat, k, &id).await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A button's data can carry any key: only the bot's own settings are ever typed, never the panel's
    #[test]
    fn only_the_bots_own_settings_are_typed() {
        for k in ["support", "ton_address", "welcome", "btn_buy", "trial_mb"] {
            assert!(typed(k), "{}", k);
        }
        for k in [
            "admin_pass",
            "api_key",
            "totp_secret",
            "bot_token",
            "btn_",
            "btn_x",
            "pricing",
            "",
        ] {
            assert!(!typed(k), "{}", k);
        }
    }

    /// Every setting's page is one the menu knows
    #[test]
    fn every_setting_has_its_page() {
        let pages = ["a:set", "a:pay", "a:trial", "a:ref", "a:apps", "a:price"];
        let all = FIELDS
            .iter()
            .map(|f| f.1)
            .chain(SWITCHES.iter().map(|s| s.1));
        for p in all {
            assert!(pages.contains(&p), "{}", p);
        }
    }
}
