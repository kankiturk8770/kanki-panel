//! The owner's side of the bot, all in the chat: this file is its menu and sends every button and typed answer to its page.
use super::*;

/// The buttons that change something (a button that starts like this); every other one only opens a page
const CHANGES: &[&str] = &[
    "tg:", "rs:", "bix:", "bsc:", "hd:", "u:dly:", "u:rst:", "u:tgl:", "u:rgn:", "p:new", "p:stdy",
    "p:on:", "p:tier:", "p:dely:", "g:go", "g:del:", "v:first:", "v:dely:", "f:del:",
];

/// What a typed answer changes, for the audit ("" = nothing by itself)
fn typed_change(w: &Wait) -> String {
    match w {
        Wait::Set(k) => format!("set:{}", k),
        Wait::Icon(k) => format!("icon:{}", k),
        Wait::Make => "account:new".into(),
        Wait::Extend(id) => format!("account:{}:extend", id),
        Wait::Rename(id) => format!("account:{}:rename", id),
        Wait::PlanField(id, f) => format!("plan:{}:{}", id, f),
        Wait::Price(k) => format!("price:{}", k),
        Wait::Broadcast(..) => "message-to-all".into(),
        Wait::Guide(_) => "guide".into(),
        Wait::AppFile(_) => "app-file".into(),
        _ => String::new(),
    }
}

/// The way back to the menu
pub(super) fn to_menu() -> Vec<(String, String)> {
    vec![b("⬅️ پنل مدیریت", "adm")]
}

/// The buttons a message to all may carry: (its letter, the button's key, the page it opens)
const SAY_BTNS: &[(char, &str, &str)] = &[
    ('u', "guide_upd", "ed:u"),
    ('s', "support", "support"),
    ('m', "my", "my"),
    ('b', "buy", "buy"),
];

impl Bot {
    /// What an admin did in the chat, in the panel's audit (who and what, never a value)
    pub(super) fn audited(&self, uid: i64, what: &str) {
        let who = format!("telegram:{}", uid);
        crate::auth::audit(&self.app, &who, "BOT", what, 200, "", "");
    }

    async fn admin_menu(&self, chat: i64, mid: i64) {
        let open: i64 = self.db().with(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM orders WHERE status IN ('pending','error')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0)
        });
        let orders = match open {
            0 => "🧾 سفارش‌های باز".to_string(),
            n => format!("🧾 سفارش‌های باز · {}", n),
        };
        let rows = vec![
            vec![b("🎁 هدیه و کد تخفیف", &format!("@{}@a:gift", GREEN))],
            vec![b(&orders, "a:orders"), b("📈 آمار فروش", "a:stats")],
            vec![b("🔍 کاربران", "a:search"), b("➕ ساخت کانفیگ", "a:make")],
            vec![
                b("📦 پلن‌ها و قیمت", "a:plans"),
                b("💳 روش‌های پرداخت", "a:pay"),
            ],
            vec![b("📣 پیام همگانی", "a:say"), b("🎬 آموزش‌ها", "a:guides")],
            vec![b("🎨 دکمه‌ها و متن‌ها", "a:looks"), b("⚙️ تنظیمات", "a:set")],
            vec![b("⬅️ بازگشت", "home")],
        ];
        let t = "👑 <b>پنل مدیریت</b>\n\n👇 یک بخش را انتخاب کنید:";
        self.edit(chat, mid, t, Some(ik(rows))).await
    }

    /// `a:<page>`: a page of the menu
    pub(super) async fn admin_page(&self, uid: i64, chat: i64, mid: i64, name: &str) {
        match name {
            "gift" => self.gift_home(chat, mid).await,
            "orders" => self.orders_page(chat, mid).await,
            "stats" => self.stats_page(chat, mid).await,
            "pay" => self.pay_page(chat, mid).await,
            "search" => self.search_page(uid, chat, mid).await,
            "make" => self.make_page(uid, chat, mid).await,
            "plans" => self.plans_page(chat, mid).await,
            "price" => self.price_page(chat, mid).await,
            "say" => self.say_page(chat, mid, "").await,
            "guides" => self.videos_page(chat, mid).await,
            "apps" => self.apps_page(uid, chat, mid).await,
            "looks" => self.looks_page(chat, mid).await,
            "btns" => self.buttons_page(chat, mid).await,
            "txts" => self.texts_page(chat, mid).await,
            "set" => self.settings_page(chat, mid).await,
            "trial" => self.trial_page(chat, mid).await,
            "ref" => self.invite_page(chat, mid).await,
            _ => self.admin_menu(chat, mid).await,
        }
    }

    /// An admin's button that is not a customer's
    pub(super) async fn admin_tap(&self, uid: i64, chat: i64, mid: i64, head: &str, rest: &str) {
        let what = format!("{}:{}", head, rest);
        if CHANGES.iter().any(|x| what.starts_with(x)) {
            self.audited(uid, &what);
        }
        match head {
            "adm" => {
                self.asked(uid);
                self.admin_menu(chat, mid).await
            }
            "a" => self.admin_page(uid, chat, mid, rest).await,
            "g" => self.gift_cb(uid, chat, mid, rest).await,
            "u" => self.user_tap(uid, chat, mid, rest).await,
            "p" => self.plan_cb(uid, chat, mid, rest).await,
            "v" => self.video_cb(uid, chat, mid, rest).await,
            "f" => self.app_file_cb(uid, chat, mid, rest).await,
            "bv" | "bic" | "bix" | "bsc" | "hd" | "tv" => {
                self.look_cb(uid, chat, mid, head, rest).await
            }
            "say" => self.say_tap(uid, chat, mid, rest).await,
            "tg" => self.switch_tap(uid, chat, mid, rest).await,
            "set" => self.set_tap(uid, chat, mid, rest).await,
            "rs" => self.reset_tap(chat, mid, rest).await,
            _ => self.admin_menu(chat, 0).await,
        }
    }

    /// What an admin typed or sent
    pub(super) async fn admin_typed(&self, uid: i64, chat: i64, w: Wait, text: &str, m: &Value) {
        let what = typed_change(&w);
        if !what.is_empty() {
            self.audited(uid, &what);
        }
        match w {
            Wait::Set(k) => self.set_typed(uid, chat, &k, text, m).await,
            Wait::Icon(k) => self.icon_typed(uid, chat, &k, m).await,
            Wait::Search => self.search_typed(uid, chat, text).await,
            Wait::Make => self.make_typed(uid, chat, text).await,
            Wait::Extend(id) => self.extend_typed(uid, chat, id, text).await,
            Wait::Rename(id) => self.rename_typed(uid, chat, id, text).await,
            Wait::PlanField(id, f) => self.plan_typed(uid, chat, id, &f, text).await,
            Wait::Price(k) => self.price_typed(uid, chat, &k, text).await,
            Wait::Broadcast(pin, under) => self.say_typed(chat, pin, &under, m).await,
            Wait::Guide(step) => self.video_typed(uid, chat, step, text, m).await,
            Wait::AppFile(step) => self.app_file_typed(uid, chat, step, m).await,
            Wait::Gift(ask) => self.gift_typed(uid, chat, ask, text).await,
            // a customer's (answered before this)
            Wait::Receipt(_) | Wait::TonTx(_) | Wait::Code | Wait::Name(_) => {}
        }
    }

    /// A question whose answer is typed: the page, with the way back
    pub(super) async fn ask_page(
        &self,
        uid: i64,
        chat: i64,
        mid: i64,
        w: Wait,
        t: &str,
        back: &str,
    ) {
        self.ask(uid, w);
        let kb = ik(vec![vec![b("⬅️ انصراف", back)]]);
        self.edit(chat, mid, t, Some(kb)).await
    }

    /// «📣 پیام همگانی»: the buttons it carries are switched on here (`on`: their letters), then it is sent
    async fn say_page(&self, chat: i64, mid: i64, on: &str) {
        let mut rows = grid(
            SAY_BTNS
                .iter()
                .map(|(c, key, _)| {
                    let chosen = on.contains(*c);
                    let next: String = SAY_BTNS
                        .iter()
                        .map(|x| x.0)
                        .filter(|x| on.contains(*x) != (x == c))
                        .collect();
                    let mark = if chosen { "✅" } else { "▫️" };
                    let name = crate::buttons::without_lead_emoji(&self.bt(key));
                    b(&format!("{} {}", mark, name), &format!("say:with:{}", next))
                })
                .collect(),
            2,
        );
        rows.push(vec![
            b("📣 فرستادن", &format!("say:send:{}", on)),
            b("📌 فرستادن و سنجاق", &format!("say:pin:{}", on)),
        ]);
        rows.push(to_menu());
        let t = "📣 <b>پیام همگانی</b>\n\n▫️ برای همه‌ی کاربران ربات\n▫️ متن، عکس، ویدیو یا فایل\n▫️ دکمه‌های زیر پیام اختیاری است؛ هر کدام را که می‌خواهید روشن کنید\n\n👇 انتخاب کنید:";
        self.edit(chat, mid, t, Some(ik(rows))).await
    }

    /// `say:with|send|pin:<letters>`
    async fn say_tap(&self, uid: i64, chat: i64, mid: i64, rest: &str) {
        let (how, on) = rest.split_once(':').unwrap_or((rest, ""));
        if !matches!(how, "send" | "pin") {
            return self.say_page(chat, mid, on).await;
        }
        let w = Wait::Broadcast(how == "pin", on.into());
        self.ask_page(uid, chat, mid, w, "📣 پیام را بفرستید:", "a:say")
            .await
    }

    /// The buttons under a message to all: each opens its page as a new message, so the message itself stays
    fn say_kb(&self, on: &str) -> Option<Value> {
        let rows: Kb = SAY_BTNS
            .iter()
            .filter(|(c, _, _)| on.contains(*c))
            .map(|(_, key, page)| {
                let to = match self.support_link().filter(|_| *key == "support") {
                    Some(l) => format!("url:{}", l),
                    None => format!("{}{}", AS_NEW, page),
                };
                vec![b(&self.bt(key), &to)]
            })
            .collect();
        (!rows.is_empty()).then(|| ik(rows))
    }

    async fn say_typed(&self, chat: i64, pin: bool, under: &str, m: &Value) {
        self.send(chat, "⏳ در حال فرستادن…", None).await;
        let id = m["message_id"].as_i64().unwrap_or(0);
        let n = self.broadcast(chat, id, pin, self.say_kb(under)).await;
        let t = page(
            "✅ پیام فرستاده شد",
            &[&fact("برای", &format!("{} نفر", n))],
        );
        self.send(chat, &t, Some(ik(vec![to_menu()]))).await;
    }
}
