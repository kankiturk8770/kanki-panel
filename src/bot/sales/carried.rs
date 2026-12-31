//! A code that comes with a button: the channel's post and the messages of a code bring it into the bot, so nobody types
//! anything. The bot keeps which code a customer came with and prices what it is for with it. What a code allows is still
//! asked at every price and once more inside the order's transaction (`deal.rs`): a link gives nothing by itself.
use super::*;

/// The start word of a code's link: `https://t.me/<bot>?start=off_KANKI20`
const WORD: &str = "off_";
/// Links opened by one person in an hour: enough to come back often, not to find a code by trying
const TRIES: u32 = 20;

pub(crate) fn migrate(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    crate::db::add_column(c, "bot_users", "came_code", "TEXT NOT NULL DEFAULT ''")
}

/// The start word that brings `code`; None for a code from an earlier version that a link cannot carry (it is typed)
pub(super) fn code_word(code: &str) -> Option<String> {
    read_code(code)
        .filter(|c| c == code)
        .map(|c| format!("{}{}", WORD, c))
}

/// The code a start word brings
pub(super) fn word_code(word: &str) -> Option<String> {
    word.strip_prefix(WORD).and_then(read_code)
}

/// What a code gives one customer now: its percent, and the tiers it takes in a new purchase and in a renewal
pub(super) struct Gives {
    pub(super) pct: i64,
    pub(super) new: Vec<&'static str>,
    pub(super) renew: Vec<&'static str>,
}

impl Bot {
    /// The code `uid` came with ("" = none)
    pub(super) fn came_code(&self, uid: i64) -> String {
        let read = self.db().rows(
            "SELECT came_code FROM bot_users WHERE tg_id=?1",
            [uid],
            |r| r.get(0),
        );
        match read {
            Ok(mut v) => v.pop().unwrap_or_default(),
            Err(e) => {
                eprintln!("bot: the code {} came with was not read: {}", uid, e);
                String::new()
            }
        }
    }

    /// Whether the code of this purchase is the one its customer came with (another one can still be typed)
    pub(super) fn is_carried(&self, uid: i64, pe: &Pending) -> bool {
        !pe.code.is_empty() && pe.code == self.came_code(uid)
    }

    /// `pe`, a purchase of tier `service`, with the code its customer came with, when that takes it. One typed for it, or
    /// the win-back one, stays.
    pub(super) fn with_carried(&self, uid: i64, pe: Pending, service: &str) -> Pending {
        if !pe.code.is_empty() || pe.kind == "upgrade" {
            return pe;
        }
        let code = self.came_code(uid);
        if code.is_empty() {
            return pe;
        }
        match self.code_on(uid, &code, pe.kind, Some(service)) {
            Ok(pct) => Pending { code, pct, ..pe },
            // it ended, was used, or is for something else: the price without it
            Err(_) => pe,
        }
    }

    /// What `code` gives `uid`: Err says why nothing (for the customer)
    fn gives(&self, uid: i64, code: &str) -> Result<Gives, String> {
        let Some(f) = CodeFacts::read(self.db(), code) else {
            return Err(CODE_GONE.into());
        };
        let on_sale = self.plans(true);
        let mut g = Gives {
            pct: 0,
            new: vec![],
            renew: vec![],
        };
        let mut why = String::from("الان پلنی برای این تخفیف در فروش نیست.");
        for s in SERVICES
            .iter()
            .map(|s| s.0)
            .filter(|s| f.is_for(s) && on_sale.iter().any(|(p, _)| p.service == *s))
        {
            for kind in ["new", "renew"]
                .into_iter()
                .filter(|k| f.applies == "all" || f.applies == *k)
            {
                match self.code_on(uid, code, kind, Some(s)) {
                    Ok(pct) => {
                        g.pct = pct;
                        if kind == "new" {
                            g.new.push(s)
                        } else {
                            g.renew.push(s)
                        }
                    }
                    Err(e) => why = e,
                }
            }
        }
        if g.pct > 0 {
            Ok(g)
        } else {
            Err(why)
        }
    }

    /// What the code `uid` came with gives now; None without one, or when it gives nothing (any more)
    pub(super) fn carried(&self, uid: i64) -> Option<Gives> {
        let code = self.came_code(uid);
        if code.is_empty() {
            return None;
        }
        self.gives(uid, &code).ok()
    }

    /// A code's button was tapped, in the channel (`/start off_…`) or under a message (`off:…`): the plans it is for, at their
    /// prices with it; one only for renewals leads to the customer's services
    pub(super) async fn came_with(&self, uid: i64, chat: i64, mid: i64, code: &str) {
        let shop = ik(vec![
            vec![b(&self.bt("buy"), "buy")],
            vec![b(&self.bt("back"), "home")],
        ]);
        if !self.admin(uid) && !crate::limit::hit("offlink", &uid.to_string(), TRIES, 3600) {
            let t = "⏳ <b>لینک تخفیف زیاد باز شد</b>\n\n▫️ کمی بعد دوباره امتحان کنید.";
            return self.edit(chat, mid, t, Some(shop)).await;
        }
        let g = match self.gives(uid, code) {
            Ok(g) => g,
            Err(why) => {
                let t = page(
                    "🎟 این تخفیف الان باز نیست",
                    &[
                        &format!("▫️ {}", why),
                        "👇 پلن‌ها را همیشه از اینجا می‌بینید:",
                    ],
                );
                return self.edit(chat, mid, &t, Some(shop)).await;
            }
        };
        if !self.note_write(
            "the code a customer came with was not kept",
            "UPDATE bot_users SET came_code=?1 WHERE tg_id=?2",
            &[&code, &uid],
        ) {
            let t = "⚠️ <b>تخفیف ثبت نشد</b>\n\n▫️ چند لحظه بعد دوباره دکمه‌ی تخفیف را بزنید.";
            return self.edit(chat, mid, t, Some(shop)).await;
        }
        if g.new.is_empty() {
            self.services_page(uid, chat, mid, true).await
        } else {
            self.open_shop(uid, chat, mid, Next::Deal).await
        }
    }

    /// «🎟 20% تخفیف Kanki VPN برای شما فعال است» over the kinds of plans ("" = no such code)
    pub(super) fn carried_line(&self, uid: i64, renew: bool) -> String {
        let Some(g) = self.carried(uid) else {
            return String::new();
        };
        let tiers = if renew { g.renew } else { g.new };
        if tiers.is_empty() {
            return String::new();
        }
        let every = tiers.len() == SERVICES.len();
        let of = if every {
            String::new()
        } else {
            format!(" {}", tiers_text(&tiers))
        };
        format!("🎟 <b>{} تخفیف{}</b> برای شما فعال است.", pct_fa(g.pct), of)
    }
}
