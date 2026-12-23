//! The owner's page of one account, and the ways to it: search and a new one
use super::*;

/// The most accounts a search lists
const FOUND: usize = 20;

/// «🟢 sara · #12» of a list
pub(super) fn user_label(u: &User) -> String {
    format!("{} {} · #{}", state_icon(u), u.username, u.id)
}

impl Bot {
    /// The accounts a name, a number or a Telegram id finds
    pub(super) fn find_users(&self, text: &str) -> Vec<User> {
        let q = text.trim().to_lowercase();
        if q.is_empty() {
            return vec![];
        }
        let mut v = self.db().users();
        v.retain(|u| {
            u.username.to_lowercase().contains(&q)
                || u.id.to_string() == q
                || u.tg_id.to_string() == q
        });
        v.truncate(FOUND);
        v
    }

    pub(super) async fn search_page(&self, uid: i64, chat: i64, mid: i64) {
        let t = "🔍 <b>کاربران</b>\n\n👇 نام اشتراک، شماره یا آیدی عددی تلگرام را بفرستید:";
        self.ask_page(uid, chat, mid, Wait::Search, t, "adm").await
    }

    pub(super) async fn search_typed(&self, uid: i64, chat: i64, text: &str) {
        let mut rows: Kb = self
            .find_users(text)
            .iter()
            .map(|u| vec![b(&user_label(u), &format!("u:inf:{}", u.id))])
            .collect();
        // the next message searches again
        self.ask(uid, Wait::Search);
        let t = if rows.is_empty() {
            "⚠️ <b>کاربری پیدا نشد</b>\n\n▫️ نام دیگری بفرستید."
        } else {
            "🔍 <b>نتیجه</b>\n\n👇 انتخاب کنید:"
        };
        rows.push(to_menu());
        self.edit(chat, 0, t, Some(ik(rows))).await
    }

    pub(super) async fn make_page(&self, uid: i64, chat: i64, mid: i64) {
        let t = "➕ <b>ساخت کانفیگ</b>\n\n▫️ قالب: <code>گیگ روز کاربر نام</code>\n▫️ مثال: <code>50 30 2 ali</code>\n▫️ کاربر و نام اختیاری است؛ 0 یعنی نامحدود\n\n👇 بفرستید:";
        self.ask_page(uid, chat, mid, Wait::Make, t, "adm").await
    }

    pub(super) async fn make_typed(&self, uid: i64, chat: i64, text: &str) {
        let made = self.make_account(text);
        match made {
            Ok(u) => {
                self.resync();
                self.user_page(chat, 0, u.id, "✅ ساخته شد").await
            }
            Err(e) => {
                let t = format!("⚠️ {}", esc(&e));
                self.ask_page(uid, chat, 0, Wait::Make, &t, "adm").await
            }
        }
    }

    /// «50 30 2 ali»: volume, days, users and name of a full account
    fn make_account(&self, text: &str) -> Result<User, String> {
        let p: Vec<&str> = text.split_whitespace().collect();
        let n = |i: usize, d: f64, lo: f64, hi: f64| match p.get(i) {
            Some(x) => bounded(x, lo, hi),
            None => Some(d),
        };
        let size = (
            n(0, -1.0, 0.0, MAX_PLAN_GB).filter(|x| *x >= 0.0),
            n(1, -1.0, 0.0, MAX_PLAN_DAYS).filter(|x| *x >= 0.0),
            n(2, 1.0, 1.0, 100.0),
        );
        let (Some(gb), Some(days), Some(conns)) = size else {
            return Err("حجم 0 تا 100000 گیگ، روز 0 تا 36500 و کاربر 1 تا 100 باشد.".into());
        };
        let name = p.get(3).copied().unwrap_or("auto");
        if name != "auto" && !valid_cfg_name(name) {
            return Err(
                "نام فقط حروف انگلیسی و عدد، 3 تا 12 حرف و اولش حرف (مثل mahtab87).".into(),
            );
        }
        let protocols = self.db().service_protocols("vip");
        self.db().create_user(
            name,
            gb,
            days as i64,
            conns as i64,
            &protocols,
            "",
            "admin",
            0,
        )
    }

    /// An account with everything that can be done to it
    async fn user_page(&self, chat: i64, mid: i64, id: i64, head: &str) {
        let Some(u) = self.db().user(id) else {
            let t = "⚠️ این اشتراک پیدا نشد.";
            return self.edit(chat, mid, t, Some(ik(vec![to_menu()]))).await;
        };
        let d = |act: &str| format!("u:{}:{}", act, id);
        let on = if u.enabled {
            "⏸ غیرفعال کن"
        } else {
            "▶️ فعال کن"
        };
        let rows = vec![
            vec![b("🎁 هدیه حجم و زمان", &format!("@{}@{}", GREEN, d("gft")))],
            vec![
                b("⏳ تمدید / افزایش", &d("ext")),
                b("🔄 صفر کردن مصرف", &d("rst")),
            ],
            vec![b(on, &d("tgl")), b("🔑 لینک و کد تازه", &d("rgn"))],
            vec![b("✏️ تغییر نام", &d("ren")), b("🗑 حذف", &d("del"))],
            vec![b("🔍 کاربر دیگر", "a:search")],
            to_menu(),
        ];
        let t = [head, &self.account_text(&u)].join("\n\n");
        self.edit(chat, mid, t.trim_start(), Some(ik(rows))).await
    }

    /// `u:<what>:<account>`
    pub(super) async fn user_tap(&self, uid: i64, chat: i64, mid: i64, rest: &str) {
        let (act, id) = rest.split_once(':').unwrap_or(("", "0"));
        let id: i64 = id.parse().unwrap_or(0);
        let back = format!("u:inf:{}", id);
        let done = match act {
            "gft" => return self.gift_one(uid, chat, mid, id).await,
            "ext" => {
                let t = "⏳ روز و گیگ را بفرستید، مثل <code>30 50</code>";
                return self
                    .ask_page(uid, chat, mid, Wait::Extend(id), t, &back)
                    .await;
            }
            "ren" => {
                let t = self.name_prompt("");
                return self
                    .ask_page(uid, chat, mid, Wait::Rename(id), &t, &back)
                    .await;
            }
            "del" => {
                let rows = vec![
                    vec![b("🗑 بله، حذف کن", &format!("u:dly:{}", id))],
                    vec![b("⬅️ نه", &back)],
                ];
                let t = "⚠️ این اشتراک کامل حذف شود؟";
                return self.edit(chat, mid, t, Some(ik(rows))).await;
            }
            "dly" => {
                if let Err(e) = crate::api::delete_user(&self.app, id) {
                    return self.admin_error(chat, mid, "حذف نشد", &e).await;
                }
                self.resync();
                let kb = ik(vec![vec![b("🔍 کاربر دیگر", "a:search")], to_menu()]);
                return self.edit(chat, mid, "🗑 اشتراک حذف شد.", Some(kb)).await;
            }
            "rst" => self
                .db()
                .exec(
                    "UPDATE users SET used_bytes=0, warned=0 WHERE id=?1",
                    &[&id],
                )
                .map(|_| "✅ مصرف صفر شد"),
            "tgl" => self
                .db()
                .exec("UPDATE users SET enabled=1-enabled WHERE id=?1", &[&id])
                .map(|_| "✅ انجام شد"),
            // the same as the panel's «new link»: new keys too, so the old configs stop working
            "rgn" => crate::api::user_action(&self.app, id, "regen", &Value::Null)
                .map(|_| "✅ لینک و کد تازه شد"),
            _ => return self.user_page(chat, mid, id, "").await,
        };
        match done {
            Ok(said) => {
                self.resync();
                self.user_page(chat, mid, id, said).await
            }
            Err(e) => self.admin_error(chat, mid, "انجام نشد", &e).await,
        }
    }

    pub(super) async fn extend_typed(&self, uid: i64, chat: i64, id: i64, text: &str) {
        let mut it = text.split_whitespace();
        let days = it.next().and_then(|x| bounded(x, 0.0, MAX_PLAN_DAYS));
        let gb = it
            .next()
            .map_or(Some(0.0), |x| bounded(x, 0.0, MAX_PLAN_GB));
        let (Some(days), Some(gb)) = (days, gb) else {
            let t = "⚠️ روز (0 تا 36500) و گیگ (0 تا 100000) را مثل <code>30 50</code> بفرستید:";
            let back = format!("u:inf:{}", id);
            return self
                .ask_page(uid, chat, 0, Wait::Extend(id), t, &back)
                .await;
        };
        let done = self.db().immediate(|c| {
            crate::db::txn::extend(c, id, days as i64, gb)?;
            crate::db::txn::promote_trial(c, id)
        });
        match done {
            Ok(()) => {
                self.resync();
                self.user_page(chat, 0, id, "✅ تمدید شد").await
            }
            Err(e) => self.admin_error(chat, 0, "تمدید نشد", &e).await,
        }
    }

    pub(super) async fn rename_typed(&self, uid: i64, chat: i64, id: i64, text: &str) {
        let back = format!("u:inf:{}", id);
        let name = match self.check_name(text, id) {
            Ok(n) => n,
            Err(e) => {
                return self
                    .ask_page(uid, chat, 0, Wait::Rename(id), &e, &back)
                    .await
            }
        };
        let done = self
            .db()
            .exec("UPDATE users SET username=?1 WHERE id=?2", &[&name, &id]);
        match done {
            Ok(_) => {
                self.resync();
                self.user_page(chat, 0, id, "✅ نام تغییر کرد؛ کد و لینک همان است")
                    .await
            }
            Err(e) => self.admin_error(chat, 0, "نام عوض نشد", &e).await,
        }
    }
}
