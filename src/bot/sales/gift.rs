//! «🎁 هدیه و کد تخفیف»: the one place where the owner gives something away. A gift is volume and days on accounts that
//! are in use; a code lowers the price of a purchase. Both are put together on one page, with the owner's own words, and go
//! to one person, a group, or (a code) the channel.
//!
//! Everything is written in one transaction when the owner says yes: what is given, the code, and who hears of it. The
//! messages go out after that; what a restart leaves over goes on at the bot's next minute, each person once.
use super::*;
use rusqlite::params;

/// The most one gift adds to an account
const MAX_GB: f64 = 1000.0;
const MAX_DAYS: i64 = 365;
const MAX_NOTE: usize = 500;
/// An account is due for renewal this long before its end, and this long after it
const DUE_BEFORE: i64 = 5 * 86_400;
const DUE_AFTER: i64 = 30 * 86_400;
/// Messages of one round (about 60 ms apart: Telegram allows some 30 a second)
const PER_ROUND: i64 = 500;
const PACE: std::time::Duration = std::time::Duration::from_millis(60);

/// The tables (forward only), and what they take the place of
pub(crate) fn migrate(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS gifts(id INTEGER PRIMARY KEY AUTOINCREMENT, gb REAL NOT NULL DEFAULT 0, days INTEGER NOT NULL DEFAULT 0,
             code TEXT NOT NULL DEFAULT '', note TEXT NOT NULL DEFAULT '', at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS gift_to(gift INTEGER NOT NULL REFERENCES gifts(id) ON DELETE CASCADE, tg INTEGER NOT NULL,
             told INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(gift, tg)) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS gift_to_tell ON gift_to(gift, tg) WHERE told=0;",
    )?;
    for (col, decl) in [
        // of an account's volume and days, what was given and not paid for: never a part of an upgrade's credit
        ("gift_gb", "REAL NOT NULL DEFAULT 0"),
        ("gift_days", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        crate::db::add_column(c, "users", col, decl)?;
    }
    Ok(())
}

/// Who gets it
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum To {
    /// an account (a gift) or its owner (a code)
    One(i64),
    /// every account in use / every customer of the bot
    All,
    /// those whose owner paid at least once
    Buyers,
    /// those whose end is near, whose volume is nearly used, or (a code) that ended lately
    Due,
    /// a code, posted in the channel
    Channel,
    /// a code that is only made
    Nobody,
}

/// What an admin's next message is for
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Ask {
    Who,
    Amount,
    Note,
    Code,
}

/// A gift or a code being put together
#[derive(Clone)]
pub(super) struct Draft {
    /// "" = a gift
    pub(super) code: String,
    /// the code is in the shop already: only sent again
    pub(super) made: bool,
    pub(super) to: To,
    pub(super) gb: f64,
    pub(super) days: i64,
    pub(super) pct: i64,
    /// 0 = no limit
    pub(super) uses: i64,
    /// how many days the code is good (0 = always)
    pub(super) valid: i64,
    pub(super) once: bool,
    /// "all" | "new" | "renew"
    pub(super) applies: &'static str,
    /// the tiers a code is for (empty = every one)
    pub(super) tiers: Vec<&'static str>,
    pub(super) note: String,
}

impl Draft {
    fn gift(to: To) -> Self {
        Draft {
            code: String::new(),
            made: false,
            to,
            gb: 0.0,
            days: 0,
            pct: 20,
            uses: 0,
            valid: 3,
            once: true,
            applies: "all",
            tiers: vec![],
            note: String::new(),
        }
    }

    fn code() -> Self {
        Draft {
            code: format!("OFF{}", crate::util::rand_digits(5)),
            ..Draft::gift(To::Nobody)
        }
    }

    fn is_gift(&self) -> bool {
        self.code.is_empty()
    }
}

/// `text` as the days and gigabytes of a gift: «5» or «5 2» = GB and days
fn read_amount(text: &str) -> Option<(f64, i64)> {
    let mut it = text.split_whitespace();
    let gb: f64 = bounded(it.next()?, 0.0, MAX_GB)?;
    let days = match it.next() {
        Some(x) => x.parse().ok().filter(|d| (0..=MAX_DAYS).contains(d))?,
        None => 0,
    };
    (it.next().is_none() && (gb > 0.0 || days > 0)).then_some(((gb * 2.0).round() / 2.0, days))
}

/// A code as an admin types it: `[A-Z0-9_-]`, 3 to 24
fn read_code(text: &str) -> Option<String> {
    let t = text.trim().to_ascii_uppercase();
    ((3..=24).contains(&t.len())
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
    .then_some(t)
}

/// «10 گیگ و 2 روز»
pub(super) fn gift_text(days: i64, gb: f64) -> String {
    let mut v = vec![];
    if gb > 0.0 {
        v.push(gb_fa(gb));
    }
    if days > 0 {
        v.push(format!("{} روز", days));
    }
    v.join(" و ")
}

/// Whether an account's renewal is due: near its end, nearly used up, or ended lately
fn due(u: &User, t: i64) -> bool {
    let end = u.expires_at > 0 && (t - DUE_AFTER..t + DUE_BEFORE).contains(&u.expires_at);
    let full = u.limit_gb > 0.0 && u.used_gb() >= u.limit_gb * 0.85;
    end || (full && !u.expired())
}

impl Bot {
    fn draft(&self, uid: i64) -> Option<Draft> {
        self.drafts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&uid)
            .cloned()
    }

    fn set_draft(&self, uid: i64, d: Draft) {
        self.drafts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(uid, d);
    }

    /// The section's first page
    pub(super) async fn gift_home(&self, chat: i64, mid: i64) {
        let t = page(
            "🎁 هدیه و کد تخفیف",
            &[
                "▫️ هدیه: حجم و روز، روی اشتراک‌های فعال\n▫️ کد تخفیف: برای یک نفر، کانال، کاربران ربات یا موعد تمدید",
                "👇 چه می‌خواهید بدهید؟",
            ],
        );
        let rows = vec![
            vec![b("🎁 هدیه‌ی حجم و روز", &format!("@{}@g:gift", GREEN))],
            vec![b("🎟 کد تخفیف تازه", &format!("@{}@g:code", GREEN))],
            vec![b("📋 کدهای من", &format!("@{}@g:codes", BLUE))],
            vec![b("⬅️ پنل مدیریت", "adm")],
        ];
        self.edit(chat, mid, &t, Some(ik(rows))).await;
    }

    /// «هدیه» on an account's page
    pub(super) async fn gift_one(&self, uid: i64, chat: i64, mid: i64, id: i64) {
        self.set_draft(uid, Draft::gift(To::One(id)));
        self.draft_page(uid, chat, mid).await;
    }

    /// Every button of the section: `g:<what>[:<value>]`
    pub(super) async fn gift_cb(&self, uid: i64, chat: i64, mid: i64, rest: &str) {
        let (what, v) = rest.split_once(':').unwrap_or((rest, ""));
        match what {
            "gift" => self.set_draft(uid, Draft::gift(To::All)),
            "code" => self.set_draft(uid, Draft::code()),
            "codes" => return self.codes_page(chat, mid).await,
            "open" => return self.code_page(uid, chat, mid, v).await,
            "del" => {
                self.note_write(
                    "a code not deleted",
                    "DELETE FROM discounts WHERE code=?1",
                    &[&v],
                );
                return self.codes_page(chat, mid).await;
            }
            _ => {}
        }
        // a tap on a page from before a restart: the draft is gone, start again
        let Some(mut d) = self.draft(uid) else {
            return self.gift_home(chat, mid).await;
        };
        let n: i64 = v.parse().unwrap_or(0);
        let next = match what {
            "one" => Some((Ask::Who, "🔍 نام اشتراک یا آیدی عددی تلگرام را بفرستید:")),
            "own" => Some((Ask::Amount, "✏️ گیگ و روز را بفرستید، مثل <code>5 2</code>\n▫️ فقط روز: <code>0 3</code>")),
            "note" => Some((Ask::Note, "📝 متن پیام را بفرستید (دلیل هدیه یا توضیح کد).\n▫️ برای برداشتن متن، یک خط تیره - بفرستید.")),
            "name" => Some((Ask::Code, "✏️ کد را بفرستید: حروف انگلیسی و عدد، مثل <code>KANKI20</code>")),
            _ => None,
        };
        if let Some((ask, text)) = next {
            self.ask(uid, Wait::Gift(ask));
            let back = Some(ik(vec![vec![b("⬅️ انصراف", "g:page")]]));
            return self.edit(chat, mid, text, back).await;
        }
        match what {
            "to" => {
                d.to = match v {
                    "all" => To::All,
                    "buyers" => To::Buyers,
                    "due" => To::Due,
                    "channel" if !d.is_gift() => To::Channel,
                    _ if !d.is_gift() => To::Nobody,
                    _ => d.to,
                }
            }
            "pick" => d.to = To::One(n),
            "gb" => d.gb = (d.gb + n as f64).min(MAX_GB),
            "day" => d.days = (d.days + n).min(MAX_DAYS),
            "zero" => (d.gb, d.days) = (0.0, 0),
            "pct" if (1..=90).contains(&n) => d.pct = n,
            "uses" if (0..=10_000).contains(&n) => d.uses = n,
            "valid" if (0..=365).contains(&n) => d.valid = n,
            "once" => d.once = !d.once,
            "for" => {
                d.applies = match v {
                    "new" => "new",
                    "renew" => "renew",
                    _ => "all",
                }
            }
            "tier" => {
                if let Some(s) = SERVICES.iter().find(|s| s.0 == v) {
                    match d.tiers.iter().position(|x| *x == s.0) {
                        Some(i) => {
                            d.tiers.remove(i);
                        }
                        None => d.tiers.push(s.0),
                    }
                }
            }
            "see" => return self.draft_ask(uid, chat, mid, &d).await,
            "go" => return self.gift_go(uid, chat, mid).await,
            _ => {}
        }
        self.set_draft(uid, d);
        self.draft_page(uid, chat, mid).await
    }

    /// What an admin typed for the draft
    pub(super) async fn gift_typed(&self, uid: i64, chat: i64, ask: Ask, text: &str) {
        let Some(mut d) = self.draft(uid) else {
            return self.gift_home(chat, 0).await;
        };
        let text = text.trim();
        let bad = match ask {
            Ask::Who => return self.gift_find(uid, chat, &d, text).await,
            Ask::Amount => match read_amount(text) {
                Some(x) => {
                    (d.gb, d.days) = x;
                    ""
                }
                None => "⚠️ گیگ (0 تا 1000) و روز (0 تا 365) را مثل <code>5 2</code> بفرستید.",
            },
            Ask::Note => {
                d.note = if text == "-" || text == "—" {
                    String::new()
                } else {
                    text.chars().take(MAX_NOTE).collect()
                };
                ""
            }
            Ask::Code => match read_code(text) {
                Some(x) => {
                    d.code = x;
                    ""
                }
                None => "⚠️ کد از 3 تا 24 حرف انگلیسی، عدد، _ یا - باشد.",
            },
        };
        if bad.is_empty() {
            self.set_draft(uid, d);
            return self.draft_page(uid, chat, 0).await;
        }
        self.ask(uid, Wait::Gift(ask));
        let back = Some(ik(vec![vec![b("⬅️ انصراف", "g:page")]]));
        self.edit(chat, 0, bad, back).await;
    }

    /// The accounts a name or a Telegram id finds, each a button
    async fn gift_find(&self, uid: i64, chat: i64, d: &Draft, text: &str) {
        let mut rows: Kb = self
            .find_users(text)
            .iter()
            // a code needs somebody to tell it to
            .filter(|u| d.is_gift() || u.tg_id > 0)
            .map(|u| vec![b(&user_label(u), &format!("g:pick:{}", u.id))])
            .collect();
        let t = if rows.is_empty() {
            self.ask(uid, Wait::Gift(Ask::Who));
            "⚠️ <b>کسی پیدا نشد</b>\n\n▫️ نام دیگری بفرستید."
        } else {
            "👇 انتخاب کنید:"
        };
        rows.push(vec![b("⬅️ انصراف", "g:page")]);
        self.edit(chat, 0, t, Some(ik(rows))).await;
    }

    /// The draft with a button for everything in it
    async fn draft_page(&self, uid: i64, chat: i64, mid: i64) {
        let Some(d) = self.draft(uid) else {
            return self.gift_home(chat, mid).await;
        };
        self.asked(uid);
        let (title, facts, mut rows) = if d.is_gift() {
            ("🎁 هدیه‌ی حجم و روز", self.gift_facts(&d), gift_rows(&d))
        } else {
            ("🎟 کد تخفیف", self.code_facts(&d), code_rows(&d))
        };
        rows.push(vec![b("👤 یک نفر", "g:one"), b("📝 متن پیام", "g:note")]);
        rows.push(vec![b("👁 پیش‌نمایش و تأیید", &format!("@{}@g:see", GREEN))]);
        if d.made {
            rows.push(vec![b("🗑 حذف کد", &format!("g:del:{}", d.code))]);
        }
        rows.push(vec![b("⬅️ هدیه و کد تخفیف", "a:gift")]);
        let note = if d.note.is_empty() {
            String::new()
        } else {
            format!("📝 {}", esc(&d.note))
        };
        self.edit(
            chat,
            mid,
            &page(title, &[&facts, &note, "👇 هر کدام را بزنید تا عوض شود:"]),
            Some(ik(rows)),
        )
        .await;
    }

    fn to_text(&self, d: &Draft) -> String {
        match d.to {
            To::One(id) => self
                .db()
                .user(id)
                .map(|u| format!("👤 {}", ltr(&esc(&u.username))))
                .unwrap_or_else(|| "⚠️ پیدا نشد".into()),
            To::All if d.is_gift() => "همه‌ی اشتراک‌های فعال".into(),
            To::All => "همه‌ی کاربران ربات".into(),
            To::Buyers => "خریدارها".into(),
            To::Due => "موعد تمدید".into(),
            To::Channel => "📢 کانال".into(),
            To::Nobody => "هیچ‌کس (فقط ساخته می‌شود)".into(),
        }
    }

    fn gift_facts(&self, d: &Draft) -> String {
        let what = gift_text(d.days, d.gb);
        [
            fact("برای", &self.to_text(d)),
            fact("مقدار", if what.is_empty() { "—" } else { &what }),
        ]
        .join("\n")
    }

    fn code_facts(&self, d: &Draft) -> String {
        let to = fact("فرستاده می‌شود به", &self.to_text(d));
        if d.made {
            let known = self.code_of(d).map(|f| f.text(&d.code)).unwrap_or_default();
            return format!("{}\n{}", known, to);
        }
        [
            fact("کد", &format!("<code>{}</code>", esc(&d.code))),
            fact("تخفیف", &pct_fa(d.pct)),
            fact("برای خرید", applies_text(d.applies)),
            fact("سرویس", &tiers_text(&d.tiers)),
            fact(
                "تعداد",
                &if d.uses == 0 {
                    "نامحدود".to_string()
                } else {
                    d.uses.to_string()
                },
            ),
            fact(
                "هر نفر",
                if d.once {
                    "یک بار"
                } else {
                    "چند بار"
                },
            ),
            fact("اعتبار", &valid_text(d.valid)),
            to,
        ]
        .join("\n")
    }

    /// The accounts a gift reaches: on, not a trial, not over, and with an end or a volume the gift can add to
    fn gift_accounts(&self, d: &Draft) -> Vec<User> {
        let t = now();
        let buyers = self.buyers();
        let one = |u: &User| matches!(d.to, To::One(id) if id == u.id);
        self.db()
            .users()
            .into_iter()
            .filter(|u| match d.to {
                To::One(_) => one(u),
                To::Buyers => buyers.contains(&u.tg_id),
                To::Due => due(u, t),
                To::All => true,
                To::Channel | To::Nobody => false,
            })
            .filter(|u| u.enabled && !u.expired() && (one(u) || u.notes != "trial"))
            .filter(|u| (d.days > 0 && u.expires_at > 0) || (d.gb > 0.0 && u.limit_gb > 0.0))
            .collect()
    }

    /// The people a code is sent to (their Telegram ids, each once)
    fn code_people(&self, d: &Draft) -> Vec<i64> {
        let t = now();
        let mut v: Vec<i64> = match d.to {
            To::One(id) => self.db().user(id).map(|u| u.tg_id).into_iter().collect(),
            To::All => self
                .db()
                .rows("SELECT tg_id FROM bot_users WHERE blocked=0", [], |r| {
                    r.get(0)
                })
                .unwrap_or_else(|e| {
                    eprintln!("bot: the customers were not read: {}", e);
                    vec![]
                }),
            To::Buyers => self.buyers().into_iter().collect(),
            To::Due => self
                .db()
                .users()
                .iter()
                .filter(|u| u.enabled && u.notes != "trial" && due(u, t))
                .map(|u| u.tg_id)
                .collect(),
            To::Channel | To::Nobody => vec![],
        };
        v.retain(|x| *x > 0);
        v.sort_unstable();
        v.dedup();
        v
    }

    fn buyers(&self) -> std::collections::HashSet<i64> {
        self.db()
            .rows(
                "SELECT DISTINCT tg_id FROM orders WHERE status='done' AND tg_id>0",
                [],
                |r| r.get(0),
            )
            .unwrap_or_else(|e| {
                eprintln!("bot: the buyers were not read: {}", e);
                vec![]
            })
            .into_iter()
            .collect()
    }

    /// What is wrong with the draft (None = it can go)
    fn draft_problem(&self, d: &Draft) -> Option<&'static str> {
        if d.is_gift() {
            if d.gb <= 0.0 && d.days <= 0 {
                return Some("مقدار هدیه را انتخاب کنید.");
            }
            if self.gift_accounts(d).is_empty() {
                return Some("اشتراکی نیست که این هدیه به آن برسد (یا نامحدود است).");
            }
        } else {
            let Some(f) = self.code_of(d) else {
                return Some("این کد دیگر نیست.");
            };
            if f.only && !matches!(d.to, To::One(_)) {
                return Some("این کد فقط برای یک نفر ساخته شده است.");
            }
            if d.to == To::Channel && self.db().get("channel").trim().is_empty() {
                return Some("کانال تنظیم نشده است (تنظیمات › کانال).");
            }
            if !matches!(d.to, To::Channel | To::Nobody) && self.code_people(d).is_empty() {
                return Some("کسی نیست که این کد برایش فرستاده شود.");
            }
        }
        None
    }

    /// «Is that right?»: what is given, to how many, and the message they get
    async fn draft_ask(&self, uid: i64, chat: i64, mid: i64, d: &Draft) {
        let back = vec![b("⬅️ بازگشت", "g:page")];
        if let Some(why) = self.draft_problem(d) {
            let t = page("⚠️ هنوز آماده نیست", &[&format!("▫️ {}", why)]);
            return self.edit(chat, mid, &t, Some(ik(vec![back]))).await;
        }
        let (title, facts, count) = if d.is_gift() {
            let n = self.gift_accounts(d).len();
            (
                "🎁 این هدیه داده شود؟",
                self.gift_facts(d),
                format!("{} اشتراک", n),
            )
        } else {
            let title = if d.to == To::Nobody {
                "🎟 این کد ساخته شود؟"
            } else {
                "🎟 این کد فرستاده شود؟"
            };
            let n = match d.to {
                To::Channel => "یک پست در کانال".to_string(),
                To::Nobody => "هیچ پیامی نمی‌رود".into(),
                _ => format!("{} نفر", self.code_people(d).len()),
            };
            (title, self.code_facts(d), n)
        };
        let t = page(
            title,
            &[
                &format!("{}\n{}", facts, fact("گیرنده", &count)),
                &format!(
                    "پیام:\n<blockquote>{}</blockquote>",
                    message(d.gb, d.days, &d.code, self.code_of(d).as_ref(), &d.note)
                ),
            ],
        );
        // (the admin's own page again when the draft is not here any more)
        self.set_draft(uid, d.clone());
        let rows = vec![
            vec![b("✅ بله، انجام بده", &format!("@{}@g:go", GREEN))],
            back,
        ];
        self.edit(chat, mid, &t, Some(ik(rows))).await;
    }

    /// `g:go`: the draft is taken (a second tap finds none), written whole, then told
    async fn gift_go(&self, uid: i64, chat: i64, mid: i64) {
        let taken = self
            .drafts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&uid);
        let Some(d) = taken else {
            return self.gift_home(chat, mid).await;
        };
        let done = vec![b("⬅️ هدیه و کد تخفیف", "a:gift")];
        let made = match self.draft_problem(&d) {
            Some(why) => Err(why.to_string()),
            None if d.is_gift() => self.write_gift(&d),
            None => self.write_code(&d),
        };
        let n = match made {
            Ok(n) => n,
            Err(e) => {
                self.set_draft(uid, d);
                let t = page("⚠️ انجام نشد", &[&format!("▫️ {}", esc(&e))]);
                let rows = vec![vec![b("✏️ ویرایش", "g:page")], done];
                return self.edit(chat, mid, &t, Some(ik(rows))).await;
            }
        };
        let mut facts = vec![];
        if d.is_gift() {
            self.resync();
            facts.push(fact("هدیه", &gift_text(d.days, d.gb)));
            facts.push(fact("اشتراک", &n.to_string()));
        } else {
            facts.push(fact("کد", &format!("<code>{}</code>", esc(&d.code))));
            facts.push(match d.to {
                To::Nobody => "▫️ کد ساخته شد؛ پیامی فرستاده نشد".into(),
                To::Channel => match self.post_code(&d).await {
                    Ok(()) => "▫️ در کانال فرستاده شد".into(),
                    Err(e) => format!(
                        "⚠️ در کانال فرستاده نشد: <code>{}</code>\n▫️ ربات باید ادمین کانال باشد",
                        esc(&e)
                    ),
                },
                _ => fact("پیام برای", &format!("{} نفر", n)),
            });
        }
        self.edit(
            chat,
            mid,
            &page("✅ انجام شد", &[&facts.join("\n")]),
            Some(ik(vec![done])),
        )
        .await;
        self.tell_gifts().await;
    }

    /// The gift on every account it is for, and its row for each owner; how many accounts got it
    fn write_gift(&self, d: &Draft) -> Result<usize, String> {
        let accounts = self.gift_accounts(d);
        self.db().immediate(|c| {
            let id = new_gift(c, d.gb, d.days, "", &d.note)?;
            let mut n = 0;
            for u in &accounts {
                if crate::db::txn::gift(c, u.id, d.days, d.gb)? {
                    n += 1;
                    tell_later(c, id, u.tg_id)?;
                }
            }
            Ok(n)
        })
    }

    /// The code in the shop, and its row for each person it is sent to; how many people
    fn write_code(&self, d: &Draft) -> Result<usize, String> {
        let people = self.code_people(d);
        let only = match d.to {
            To::One(_) => people.first().copied().unwrap_or(0),
            _ => 0,
        };
        let t = now();
        self.db().immediate(|c| {
            if !d.made {
                let n = c
                    .execute(
                        "INSERT OR IGNORE INTO discounts(code,percent,uses_left,expires,per_user,applies,tiers,tg) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                        params![d.code, d.pct, if d.uses == 0 { -1 } else { d.uses }, if d.valid == 0 { 0 } else { t + d.valid * 86_400 },
                            i64::from(d.once), d.applies, d.tiers.join(","), only],
                    )
                    .map_err(sqlerr)?;
                if n != 1 {
                    return Err("این کد از قبل هست؛ نام دیگری بگذارید.".into());
                }
            }
            if people.is_empty() {
                return Ok(0);
            }
            let id = new_gift(c, 0.0, 0, &d.code, &d.note)?;
            for tg in &people {
                tell_later(c, id, *tg)?;
            }
            Ok(people.len())
        })
    }

    /// The code as a post of the channel, with a button into the bot's shop
    async fn post_code(&self, d: &Draft) -> Result<(), String> {
        let me = self.my_username().await;
        let mut body = json!({"chat_id": self.db().get("channel").trim(), "parse_mode": "HTML", "disable_web_page_preview": true,
            "text": message(0.0, 0, &d.code, self.code_of(d).as_ref(), &d.note)});
        if !me.is_empty() {
            body["reply_markup"] = ik(vec![vec![b(
                &self.bt("buy"),
                &format!("url:https://t.me/{}?start=buy", me),
            )]]);
        }
        self.call_res("sendMessage", body).await.map(|_| ())
    }

    /// Everyone who got something and does not know it yet hears of it, each once: marked first, so a restart in the
    /// middle never sends a message twice
    pub(super) async fn tell_gifts(&self) {
        // one at a time: the bot's minute and an admin's «go» together would tell people twice
        static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _one = ONE.lock().await;
        type Row = (i64, i64, f64, i64, String, String);
        let rows: Vec<Row> = self
            .db()
            .rows(
                "SELECT t.gift, t.tg, g.gb, g.days, g.code, g.note FROM gift_to t JOIN gifts g ON g.id=t.gift WHERE t.told=0 ORDER BY t.gift, t.tg LIMIT ?1",
                [PER_ROUND],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .unwrap_or_else(|e| {
                eprintln!("bot: the gifts to tell were not read: {}", e);
                vec![]
            });
        for (id, tg, gb, days, code, note) in rows {
            let marked = self.db().exec(
                "UPDATE gift_to SET told=1 WHERE gift=?1 AND tg=?2 AND told=0",
                &[&id, &tg],
            );
            match marked {
                Ok(1) => {}
                Ok(_) => continue,
                Err(e) => return eprintln!("bot: gift {} not marked as told: {}", id, e),
            }
            let facts = CodeFacts::read(self.db(), &code);
            // a code that was deleted before its message went out is not told any more
            if !code.is_empty() && facts.is_none() {
                continue;
            }
            let mut text = message(gb, days, &code, facts.as_ref(), &note);
            let kb = if code.is_empty() {
                let accounts: Vec<String> = self
                    .db()
                    .users_of_tg(tg)
                    .iter()
                    .filter(|u| u.enabled && !u.expired())
                    .map(|u| self.left_facts(u))
                    .collect();
                text = format!("{}\n\n{}", text, accounts.join("\n\n"));
                vec![vec![b(&self.bt("my"), "my")]]
            } else {
                match facts.map(|f| f.applies).as_deref() {
                    Some("renew") => vec![vec![b(&self.bt("renew_this"), "renew")]],
                    Some("new") => vec![vec![b(&self.bt("buy"), "buy")]],
                    _ => vec![vec![
                        b(&self.bt("buy"), "buy"),
                        b(&self.bt("renew_this"), "renew"),
                    ]],
                }
            };
            self.send_or_mark(tg, &text, ik(kb)).await;
            tokio::time::sleep(PACE).await;
        }
    }

    /// The codes of the shop, each a button
    async fn codes_page(&self, chat: i64, mid: i64) {
        let rows: Vec<(String, i64, i64)> = match self.db().rows(
            "SELECT code,percent,uses_left FROM discounts ORDER BY rowid DESC LIMIT 40",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ) {
            Ok(v) => v,
            Err(e) => return self.admin_error(chat, mid, "خواندن کدها نشد", &e).await,
        };
        let mut kb: Kb = rows
            .iter()
            .map(|(code, pct, uses)| {
                let left = match uses {
                    n if *n < 0 => "نامحدود".to_string(),
                    n => format!("{} بار", n),
                };
                vec![b(
                    &format!("🎟 {} · {}% · {}", code, pct, left),
                    &format!("g:open:{}", code),
                )]
            })
            .collect();
        kb.push(vec![b("➕ کد تازه", "g:code")]);
        kb.push(vec![b("⬅️ هدیه و کد تخفیف", "a:gift")]);
        let t = if rows.is_empty() {
            "📋 <b>کدهای تخفیف</b>\n\n▫️ هنوز کدی نیست."
        } else {
            "📋 <b>کدهای تخفیف</b>\n\n👇 برای فرستادن دوباره یا حذف بزنید:"
        };
        self.edit(chat, mid, t, Some(ik(kb))).await;
    }

    /// A code of the shop, opened to be sent again or deleted
    async fn code_page(&self, uid: i64, chat: i64, mid: i64, code: &str) {
        if CodeFacts::read(self.db(), code).is_none() {
            return self.codes_page(chat, mid).await;
        }
        self.set_draft(
            uid,
            Draft {
                code: code.into(),
                made: true,
                ..Draft::code()
            },
        );
        self.draft_page(uid, chat, mid).await;
    }

    /// What the draft's code gives: a new one as it is put together, one of the shop as it is there
    fn code_of(&self, d: &Draft) -> Option<CodeFacts> {
        if d.made {
            CodeFacts::read(self.db(), &d.code)
        } else {
            Some(CodeFacts::of(d))
        }
    }
}

/// A new row of `gifts`
fn new_gift(
    c: &rusqlite::Connection,
    gb: f64,
    days: i64,
    code: &str,
    note: &str,
) -> Result<i64, String> {
    c.execute(
        "INSERT INTO gifts(gb,days,code,note,at) VALUES(?1,?2,?3,?4,?5)",
        params![gb, days, code, note, now()],
    )
    .map_err(sqlerr)?;
    Ok(c.last_insert_rowid())
}

/// `tg` hears of the gift once, however many of their accounts got it
fn tell_later(c: &rusqlite::Connection, gift: i64, tg: i64) -> Result<(), String> {
    if tg > 0 {
        c.execute(
            "INSERT OR IGNORE INTO gift_to(gift,tg) VALUES(?1,?2)",
            [gift, tg],
        )
        .map_err(sqlerr)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_amount_and_a_code_are_read_or_refused() {
        assert_eq!(read_amount("5"), Some((5.0, 0)));
        assert_eq!(read_amount(" 2.5  7 "), Some((2.5, 7)));
        assert_eq!(read_amount("0 3"), Some((0.0, 3)));
        for bad in [
            "", "0", "0 0", "x", "5 x", "inf", "-1", "2000", "5 400", "5 2 1",
        ] {
            assert_eq!(read_amount(bad), None, "{:?}", bad);
        }
        assert_eq!(read_code(" kanki-20 ").as_deref(), Some("KANKI-20"));
        for bad in ["", "ab", "a b c", "کد۱۲", "x;drop", &"A".repeat(25)] {
            assert_eq!(read_code(bad), None, "{:?}", bad);
        }
    }

    #[test]
    fn a_renewal_is_due_near_the_end_or_nearly_used_up() {
        let t = now();
        let u = |ends: i64, used_gb: f64| User {
            expires_at: ends,
            limit_gb: 10.0,
            used_bytes: (used_gb * 1_073_741_824.0) as i64,
            ..crate::db::test_user()
        };
        assert!(due(&u(t + 86_400, 0.0), t));
        assert!(due(&u(t - 86_400, 0.0), t), "it ended yesterday");
        assert!(due(&u(t + 20 * 86_400, 9.0), t));
        assert!(!due(&u(t + 20 * 86_400, 1.0), t));
        assert!(!due(&u(t - 40 * 86_400, 9.0), t), "gone for long");
    }
}
