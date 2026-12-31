//! «🔄 اشتراک را به‌روز کنید» (4.6.7): the owner's own words to every customer, and under them the ready steps and
//! buttons of what this customer has: the app's own refresh, the update button of a V2Ray app, or the fresh files of
//! AmneziaVPN and WireGuard. One message a person, whatever number of accounts they have. Whom it goes to is written with
//! it: after a restart the bot goes on with whoever is left, and nobody gets it twice.
use super::*;
use crate::access::Tier;
use rusqlite::params;
use std::collections::BTreeMap;

/// The owner's words until they are sent (as HTML), and the services left out
const NOTE: &str = "upd_note";
const SKIP: &str = "upd_skip";
/// The longest text of the owner, as Telegram counts it (UTF-16): with every ready part it still fits one message (4096)
const MAX_TEXT: usize = 1500;
/// Accounts of one service that get a button each
const MOST_ACCOUNTS: usize = 5;
/// People told in one round of the bot's minute, and the pace (Telegram's limit is 30 messages a second)
const PER_ROUND: i64 = 500;
const PACE: std::time::Duration = std::time::Duration::from_millis(60);
/// A message everybody got is forgotten after this
const KEEP_SECS: i64 = 90 * 86_400;

const SERVICES: [Tier; 3] = [Tier::Vip, Tier::Basic, Tier::Pro];

pub(crate) fn migrate(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS notices(id INTEGER PRIMARY KEY, note TEXT NOT NULL DEFAULT '', skip TEXT NOT NULL DEFAULT '',
             at INTEGER NOT NULL, done INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS notice_to(notice INTEGER NOT NULL REFERENCES notices(id) ON DELETE CASCADE, tg INTEGER NOT NULL,
             told INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(notice, tg)) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS notice_to_tell ON notice_to(notice, tg) WHERE told=0;",
    )
}

/// What an account is updated by: a strict one by its own service's way, one from before 3.82 by each it was given
fn services_of(u: &User) -> Vec<Tier> {
    let has = [u.shows_code(), u.shows_v2(), u.shows_wg()];
    SERVICES
        .into_iter()
        .zip(has)
        .filter(|(_, h)| *h)
        .map(|(t, _)| t)
        .collect()
}

/// The services as they are stored («basic,pro»)
fn read_skip(v: &str) -> Vec<Tier> {
    v.split(',').filter_map(Tier::parse).collect()
}

/// The steps of one service
fn steps(t: Tier) -> String {
    let how = match t {
        Tier::Vip => "1️⃣ برنامه را باز کنید\n2️⃣ به بخش <b>اشتراک من</b> بروید\n3️⃣ دکمه‌ی <b>به‌روزرسانی</b> را بزنید و دوباره وصل شوید".to_string(),
        Tier::Basic => format!(
            "1️⃣ برنامه‌ی V2Ray خود را باز کنید\n2️⃣ دکمه‌ی به‌روزرسانی اشتراک را بزنید:\n{}\n3️⃣ یک سرور انتخاب کنید و وصل شوید",
            [
                ("اندروید", "⋮ › Update subscription"),
                ("آیفون", "Configs › 🔄"),
                ("ویندوز", "Subscription group › Update"),
            ]
            .map(|(os, path)| format!("▫️ {}: {}", os, ltr(&format!("<code>{}</code>", path))))
            .join("\n")
        ),
        Tier::Pro => "1️⃣ دکمه‌ی <b>دریافت فایل‌های تازه</b> را بزنید 👇\n2️⃣ فایل تازه را جای فایل قبلی در برنامه باز کنید\n3️⃣ یک سرور انتخاب کنید و وصل شوید\n\n⚠️ برنامه‌ی AmneziaVPN باید نسخه‌ی 5 یا بالاتر باشد؛ اگر قدیمی است، اول آن را به‌روز کنید.".to_string(),
    };
    format!("<b>{}</b>\n\n{}", tier_name(t), how)
}

/// The message of someone who has these services
fn notice(note: &str, has: &[Tier]) -> String {
    let note = match note {
        "" => "▫️ سرورها تازه شدند\n▫️ برای اتصال بهتر، همین حالا یک بار اشتراک خود را به‌روز کنید",
        n => n,
    };
    let parts: Vec<String> = std::iter::once(note.to_string())
        .chain(
            SERVICES
                .iter()
                .filter(|t| has.contains(t))
                .map(|t| steps(*t)),
        )
        .collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    page("🔄 اشتراک خود را به‌روز کنید", &parts)
}

/// What the owner typed as HTML: their premium emoji kept, everything else as it was typed. A sign HTML knows gives its
/// place to one other character while the emoji are placed (they are counted in the text as it came).
fn as_html(text: &str, m: &Value) -> String {
    const SIGNS: [(char, char, &str); 3] = [
        ('&', '\u{E000}', "&amp;"),
        ('<', '\u{E001}', "&lt;"),
        ('>', '\u{E002}', "&gt;"),
    ];
    let mut t: String = text
        .chars()
        .filter(|c| !SIGNS.iter().any(|s| s.1 == *c))
        .collect();
    for (sign, stand_in, _) in SIGNS {
        t = t.replace(sign, &stand_in.to_string());
    }
    let mut t = crate::buttons::keep_custom_emoji(&t, m);
    for (_, stand_in, html) in SIGNS {
        t = t.replace(stand_in, html);
    }
    t
}

impl Bot {
    /// Everyone with a working account of a service that is not left out, with those accounts
    fn upd_people(&self, skip: &[Tier]) -> Result<BTreeMap<i64, Vec<User>>, String> {
        let gone: Vec<i64> =
            self.db()
                .rows("SELECT tg_id FROM bot_users WHERE blocked=1", [], |r| {
                    r.get(0)
                })?;
        let mut to: BTreeMap<i64, Vec<User>> = BTreeMap::new();
        for u in self.db().users() {
            let wanted = services_of(&u).iter().any(|t| !skip.contains(t));
            if u.tg_id > 0 && u.active() && wanted && !gone.contains(&u.tg_id) {
                to.entry(u.tg_id).or_default().push(u);
            }
        }
        Ok(to)
    }

    /// The files of an account one by one, for the WireGuard and AmneziaWG apps
    fn file_row(&self, u: &User) -> Option<Vec<(String, String)>> {
        let have = self.protos_of(u);
        let row: Vec<(String, String)> = [("wireguard", "w"), ("amneziawg", "a")]
            .iter()
            .filter(|(p, _)| have.contains(p))
            .map(|(_, c)| {
                b(
                    &self.bt(&format!("cfg_{}", c)),
                    &format!("cfg:{}:{}", u.id, c),
                )
            })
            .collect();
        (!row.is_empty()).then_some(row)
    }

    /// The message of one person: their services and the buttons of their accounts
    fn upd_message(&self, note: &str, skip: &[Tier], accounts: &[User]) -> (String, Kb) {
        let has: Vec<Tier> = SERVICES
            .into_iter()
            .filter(|t| !skip.contains(t) && accounts.iter().any(|u| services_of(u).contains(t)))
            .collect();
        // which account a button is of, when there are several
        let name = |u: &User| match accounts.len() {
            1 => String::new(),
            _ => format!(" · {}", u.username),
        };
        let mut rows: Kb = vec![];
        for t in &has {
            let own = |u: &&User| services_of(u).contains(t);
            for u in accounts.iter().filter(own).take(MOST_ACCOUNTS) {
                match t {
                    Tier::Vip => {}
                    Tier::Basic => rows.push(vec![b(
                        &format!("📋 کپی لینک اشتراک{}", name(u)),
                        &format!("copy:{}", crate::api::account_link(&self.app, u)),
                    )]),
                    Tier::Pro => {
                        rows.push(vec![b(
                            &format!("📦 دریافت فایل‌های تازه{}", name(u)),
                            &format!("@{}@amz:{}", GREEN, u.id),
                        )]);
                        if accounts.len() == 1 {
                            rows.extend(self.file_row(u));
                        }
                    }
                }
            }
        }
        if has.contains(&Tier::Vip) && !crate::apps::phones(&self.app).is_empty() {
            rows.push(vec![b(&self.bt("app"), "app2")]);
        }
        (notice(note, &has), rows)
    }

    /// «🔄 اشتراک را به‌روز کنید»: the words, and which services it is for
    pub(super) async fn upd_page(&self, chat: i64, mid: i64) {
        let skip = read_skip(&self.db().get(SKIP));
        let (all, people) = match (self.upd_people(&[]), self.upd_people(&skip)) {
            (Ok(a), Ok(p)) => (a, p.len()),
            (Err(e), _) | (_, Err(e)) => {
                return self.admin_error(chat, mid, "خواندن مشتری‌ها نشد", &e).await
            }
        };
        let note = self.db().get(NOTE);
        let words = match note.as_str() {
            "" => "متن آماده".to_string(),
            n => format!("متن شما:\n<blockquote>{}</blockquote>", n),
        };
        let t = page(
            "🔄 پیام به‌روزرسانی اشتراک",
            &[
                "▫️ هر مشتری متن شما را می‌گیرد\n▫️ راهنما و دکمه‌ی سرویس خودش آماده زیر آن می‌آید",
                &format!("✏️ {}", words),
                &fact("گیرنده", &format!("{} نفر", people)),
                "👇 سرویس‌ها را انتخاب کنید:",
            ],
        );
        let mut rows: Kb = SERVICES
            .iter()
            .map(|t| {
                let n = all
                    .values()
                    .filter(|v| v.iter().any(|u| services_of(u).contains(t)))
                    .count();
                vec![mark(
                    !skip.contains(t),
                    // (a name in Latin letters first would turn the line around: the mark keeps it right to left)
                    &format!("{} · {} نفر", t.badge().replacen(' ', " \u{200F}", 1), n),
                    &format!("upd:t:{}", t.as_str()),
                )]
            })
            .collect();
        rows.push(vec![
            b("✏️ متن پیام", "upd:note"),
            b("👁 پیش‌نمایش", &format!("@{}@upd:see", GREEN)),
        ]);
        rows.push(vec![b("⬅️ پیام همگانی", "a:say")]);
        self.edit(chat, mid, &t, Some(ik(rows))).await
    }

    /// `upd:<what>`: a button of the page
    pub(super) async fn upd_tap(&self, uid: i64, chat: i64, mid: i64, rest: &str) {
        let (what, v) = rest.split_once(':').unwrap_or((rest, ""));
        match what {
            "t" => {
                let mut skip = read_skip(&self.db().get(SKIP));
                if let Some(t) = Tier::parse(v) {
                    match skip.iter().position(|x| *x == t) {
                        Some(i) => {
                            skip.remove(i);
                        }
                        None => skip.push(t),
                    }
                    self.save_skip(&skip);
                }
                self.upd_page(chat, mid).await
            }
            // from the message that says the AmneziaWG of the servers changed: only who has those configs
            "awg" => {
                self.save_skip(&[Tier::Basic]);
                self.upd_page(chat, 0).await
            }
            "note" => {
                let t = format!("✏️ متن پیام را بفرستید (تا {} حرف)\n\n▫️ عنوان، راهنما و دکمه‌ها خودشان آماده‌اند\n▫️ برای متن آماده، یک خط تیره - بفرستید", MAX_TEXT);
                self.ask_page(uid, chat, mid, Wait::Refresh, &t, "a:upd")
                    .await
            }
            "see" => self.upd_preview(chat, mid).await,
            "go" => self.upd_go(chat, mid, v.parse().unwrap_or(0)).await,
            _ => self.upd_page(chat, mid).await,
        }
    }

    fn save_skip(&self, skip: &[Tier]) {
        let v: Vec<&str> = skip.iter().map(|t| t.as_str()).collect();
        self.db().set(SKIP, &v.join(","));
    }

    /// The words the owner typed
    pub(super) async fn upd_typed(&self, uid: i64, chat: i64, text: &str, m: &Value) {
        let long = text.encode_utf16().count();
        if text.is_empty() || long > MAX_TEXT {
            let t = match long {
                0 => "✏️ یک متن بفرستید:".to_string(),
                n => format!(
                    "⚠️ متن {} حرف است؛ تا {} حرف جا می‌شود. کوتاه‌تر بفرستید:",
                    n, MAX_TEXT
                ),
            };
            return self
                .ask_page(uid, chat, 0, Wait::Refresh, &t, "a:upd")
                .await;
        }
        let note = match text {
            "-" | "—" => String::new(),
            t => as_html(t, m),
        };
        self.db().set(NOTE, &note);
        self.upd_page(chat, 0).await
    }

    /// Each kind of customer's message as they will see it, then the question
    async fn upd_preview(&self, chat: i64, mid: i64) {
        let (note, skip) = (self.db().get(NOTE), read_skip(&self.db().get(SKIP)));
        let next = self
            .db()
            .rows("SELECT COALESCE(MAX(id),0)+1 FROM notices", [], |r| {
                r.get::<_, i64>(0)
            });
        let (people, next) = match (self.upd_people(&skip), next) {
            (Ok(p), Ok(n)) => (p, n.first().copied().unwrap_or(1)),
            (Err(e), _) | (_, Err(e)) => {
                return self.admin_error(chat, mid, "پیش‌نمایش نشد", &e).await
            }
        };
        if people.is_empty() {
            let t = "🔄 <b>گیرنده‌ای نیست</b>\n\n▫️ هیچ مشتری با این سرویس‌ها اشتراک فعال ندارد.";
            let back = ik(vec![vec![b("⬅️ بازگشت", "a:upd")]]);
            return self.edit(chat, mid, t, Some(back)).await;
        }
        for t in SERVICES.iter().filter(|t| !skip.contains(t)) {
            let Some(u) = people
                .values()
                .flatten()
                .find(|u| services_of(u).contains(t))
            else {
                continue;
            };
            let others: Vec<Tier> = SERVICES.into_iter().filter(|x| x != t).collect();
            let (text, mut rows) = self.upd_message(&note, &others, std::slice::from_ref(u));
            // the buttons are a customer's: here they only say so
            for x in rows.iter_mut().flatten() {
                let green = x.1.starts_with("copy:") || x.1.starts_with(&format!("@{}@", GREEN));
                x.1 = match green {
                    true => format!("@{}@upx:1", GREEN),
                    false => "upx:1".to_string(),
                };
            }
            if self.send(chat, &text, Some(ik(rows))).await.is_none() {
                let t = "⚠️ <b>تلگرام این متن را قبول نکرد</b>\n\n👇 متن را عوض کنید:";
                let rows = vec![vec![b("✏️ متن پیام", "upd:note")]];
                self.send(chat, t, Some(ik(rows))).await;
                return;
            }
        }
        let t = page(
            "👆 مشتری‌ها این را می‌بینند",
            &[&format!(
                "▫️ هر نفر یک پیام، با بخش سرویس خودش\n{}",
                fact("گیرنده", &format!("{} نفر", people.len()))
            )],
        );
        let rows = vec![
            vec![b(
                &format!("✅ فرستادن برای {} نفر", people.len()),
                &format!("@{}@upd:go:{}", GREEN, next),
            )],
            vec![b("✏️ ویرایش", "a:upd")],
        ];
        self.send(chat, &t, Some(ik(rows))).await;
    }

    /// `upd:go:<number>`: the message with that number is written once, whatever is tapped again, then told
    async fn upd_go(&self, chat: i64, mid: i64, id: i64) {
        let (note, skip) = (self.db().get(NOTE), self.db().get(SKIP));
        let made = self.upd_people(&read_skip(&skip)).and_then(|people| {
            self.db().immediate(|c| {
                c.execute("DELETE FROM notices WHERE done=1 AND at<?1", [now() - KEEP_SECS])
                    .map_err(sqlerr)?;
                let new = c
                    .execute(
                        "INSERT INTO notices(id,note,skip,at) SELECT ?1,?2,?3,?4 WHERE ?1=(SELECT COALESCE(MAX(id),0)+1 FROM notices)",
                        params![id, note, skip, now()],
                    )
                    .map_err(sqlerr)?;
                if new != 1 {
                    return Ok(None);
                }
                for tg in people.keys() {
                    c.execute("INSERT INTO notice_to(notice,tg) VALUES(?1,?2)", [id, *tg])
                        .map_err(sqlerr)?;
                }
                Ok(Some(people.len()))
            })
        });
        let back = Some(ik(vec![vec![b("⬅️ پیام همگانی", "a:say")]]));
        let n = match made {
            Ok(Some(n)) => n,
            Ok(None) => {
                let t = "🔄 <b>این پیام قبلاً فرستاده شده است</b>";
                return self.edit(chat, mid, t, back).await;
            }
            Err(e) => return self.admin_error(chat, mid, "پیام نوشته نشد", &e).await,
        };
        self.db().set(NOTE, "");
        self.db().set(SKIP, "");
        let t = page(
            "📤 پیام در حال فرستادن است",
            &[&format!(
                "{}\n▫️ نتیجه همین‌جا اعلام می‌شود",
                fact("گیرنده", &format!("{} نفر", n))
            )],
        );
        self.edit(chat, mid, &t, back).await;
        self.tell_notices().await;
    }

    /// The people who were not told yet, in the order of the messages; each is marked first, so a message is never sent
    /// twice (told: 0 = waiting, 1 = sent, 2 = did not arrive, 3 = nothing left to tell them of)
    pub(super) async fn tell_notices(&self) {
        // one at a time: the bot's minute and the owner's «go» together would tell people twice
        static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _one = ONE.lock().await;
        type Row = (i64, i64, String, String);
        let rows: Vec<Row> = match self.db().rows(
            "SELECT t.notice, t.tg, n.note, n.skip FROM notice_to t JOIN notices n ON n.id=t.notice WHERE t.told=0 ORDER BY t.notice, t.tg LIMIT ?1",
            [PER_ROUND],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        ) {
            Ok(v) => v,
            Err(e) => return eprintln!("bot: the update messages were not read: {}", e),
        };
        let told = |to: i64, was: i64, id: i64, tg: i64| {
            self.db().exec(
                "UPDATE notice_to SET told=?1 WHERE notice=?2 AND tg=?3 AND told=?4",
                &[&to, &id, &tg, &was],
            )
        };
        let not_sent = |to: i64, id: i64, tg: i64| {
            if let Err(e) = told(to, 1, id, tg) {
                eprintln!("bot: update message {} not counted: {}", id, e);
            }
        };
        for (id, tg, note, skip) in rows {
            match told(1, 0, id, tg) {
                Ok(1) => {}
                Ok(_) => continue,
                Err(e) => return eprintln!("bot: update message {} not marked: {}", id, e),
            }
            // (what they have now: an account that ended or went away meanwhile is not told of)
            let skip = read_skip(&skip);
            let mut accounts = self.db().users_of_tg(tg);
            accounts.retain(|u| u.active() && services_of(u).iter().any(|t| !skip.contains(t)));
            if accounts.is_empty() {
                not_sent(3, id, tg);
                continue;
            }
            let (text, rows) = self.upd_message(&note, &skip, &accounts);
            if !self.send_or_mark(tg, &text, ik(rows)).await {
                not_sent(2, id, tg);
            }
            tokio::time::sleep(PACE).await;
        }
        self.notices_done().await;
    }

    /// The owner hears once how a message went, when everybody was told
    async fn notices_done(&self) {
        let over: Vec<(i64, i64, i64)> = match self.db().rows(
            "SELECT n.id, SUM(t.told=1), SUM(t.told=2) FROM notices n JOIN notice_to t ON t.notice=n.id WHERE n.done=0 GROUP BY n.id HAVING SUM(t.told=0)=0",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ) {
            Ok(v) => v,
            Err(e) => return eprintln!("bot: the finished update messages were not read: {}", e),
        };
        for (id, came, lost) in over {
            match self
                .db()
                .exec("UPDATE notices SET done=1 WHERE id=?1 AND done=0", &[&id])
            {
                Ok(1) => {}
                Ok(_) => continue,
                Err(e) => return eprintln!("bot: update message {} not closed: {}", id, e),
            }
            let mut facts = vec![fact("رسید به", &format!("{} نفر", came))];
            if lost > 0 {
                let n = format!("{} نفر", lost);
                facts.push(format!("{} (ربات را بسته‌اند)", fact("نرسید به", &n)));
            }
            let t = page("✅ پیام به‌روزرسانی فرستاده شد", &[&facts.join("\n")]);
            self.notify_admins(&t, None).await;
        }
    }

    /// The servers whose AmneziaWG just changed by itself: their old files are over, so the owner gets the message for the
    /// customers one tap away
    pub(super) async fn tell_awg_news(&self) {
        let names = crate::awgset::take_news(&self.app, now());
        if names.is_empty() {
            return;
        }
        let mut list: Vec<String> = names.iter().take(20).map(|n| ltr(&esc(n))).collect();
        if names.len() > list.len() {
            list.push(format!("{} سرور دیگر", names.len() - list.len()));
        }
        let t = page(
            "🛡️ آمنزیا روی سرورها به‌روز شد",
            &[
                &format!(
                    "{}\n▫️ نسل {} با همه‌ی تنظیماتش روشن است\n▫️ شروع اتصال شبیه باز کردن یک سایت واقعی است",
                    fact("سرورها", &list.join("، ")),
                    ltr("3.1")
                ),
                "⚠️ فایل‌های قبلی آمنزیا روی این سرورها دیگر وصل نمی‌شوند.",
                "👇 با پیام آماده به مشتری‌ها بگویید اشتراک خود را به‌روز کنند:",
            ],
        );
        let rows = vec![vec![b(
            "🔄 پیام به‌روزرسانی اشتراک",
            &format!("@{}@upd:awg", GREEN),
        )]];
        self.notify_admins(&t, Some(ik(rows))).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The longest text with every part fits one message of Telegram, tags aside
    #[test]
    fn the_longest_message_fits() {
        let t = notice(&"ن".repeat(MAX_TEXT), &SERVICES);
        let mut plain = String::new();
        let mut tag = false;
        for c in t.chars() {
            match c {
                '<' => tag = true,
                '>' => tag = false,
                c if !tag => plain.push(c),
                _ => {}
            }
        }
        let n = plain.encode_utf16().count();
        assert!(n > MAX_TEXT && n <= 4096, "{}", n);
    }

    /// The owner's words stay words, and their premium emoji stay where they were
    #[test]
    fn the_owners_words_are_text() {
        let m = json!({"entities": [{"type": "custom_emoji", "offset": 8, "length": 2, "custom_emoji_id": "5368324170671202286"}]});
        assert_eq!(
            as_html("<b> & 1\n🔥 <a>", &m),
            "&lt;b&gt; &amp; 1\n<tg-emoji emoji-id=\"5368324170671202286\">🔥</tg-emoji> &lt;a&gt;"
        );
    }
}
