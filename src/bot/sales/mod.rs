//! The sales bot: the shop and its payments (card to card, TON, Telegram Stars), the customers' services, and everything the
//! owner manages, all in the chat. One file a task; `Bot` is the one state they share.
use crate::db::User;
use crate::deal::{Buy, Deal};
use crate::util::{cfg_name_from, esc, now, valid_cfg_name};
use crate::{sync, App};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

mod account;
mod admin;
mod admin_guides;
mod admin_look;
mod admin_money;
mod admin_plans;
mod admin_settings;
mod admin_trial;
mod admin_users;
mod apps;
mod buy;
mod callback;
mod carried;
mod checkout;
mod configs;
mod deliver;
mod gift;
mod gift_draft;
mod gift_words;
mod guide;
mod keep;
mod look;
mod message;
mod names;
mod order;
mod plan;
mod price;
mod receipt;
mod referral;
mod refresh;
mod revenue;
mod stars;
mod telegram;
#[cfg(test)]
mod tests;
mod ton;
mod trial;
mod upgrade;
mod words;

use admin::*;
use admin_guides::*;
use admin_users::*;
use apps::*;
use buy::*;
pub(crate) use carried::migrate as migrate_carried;
use carried::*;
use checkout::*;
pub(crate) use configs::*;
use deliver::*;
pub(crate) use gift::migrate as migrate_gifts;
use gift_draft::*;
use gift_words::*;
use guide::*;
pub(crate) use look::*;
use order::*;
pub(crate) use plan::*;
use price::*;
use referral::*;
pub(crate) use refresh::migrate as migrate_notices;
pub(crate) use revenue::*;
pub(crate) use trial::migrate as migrate_trials;
use trial::*;
use upgrade::*;
pub(crate) use words::*;

/// What a person's next message is for
#[derive(Clone)]
enum Wait {
    /// the receipt of a card payment, for exactly what the customer was told to pay
    Receipt(Box<Quoted>),
    /// a TON order: the customer may send the transaction's link
    TonTx(i64),
    /// a discount code for the purchase that is open
    Code,
    /// the name of the first account, then this goes on
    Name(Next),
    /// everything below is an admin's
    Set(String),
    Icon(String),
    Search,
    Make,
    Extend(i64),
    Rename(i64),
    PlanField(i64, String),
    Price(String),
    /// a message for every customer (true = pinned)
    Broadcast(bool),
    /// the owner's words of «🔄 اشتراک را به‌روز کنید» (`refresh.rs`)
    Refresh,
    Guide(GuideStep),
    /// one of the app's files (`APP_STEPS`)
    AppFile(usize),
    Gift(Ask),
}

/// Where a purchase or a trial goes on once the customer has a name
#[derive(Clone, Copy, PartialEq)]
enum Next {
    Buy,
    /// the plans of the code the customer came with (`carried.rs`)
    Deal,
    /// a free trial of this kind (None: a button from before the kinds, which lead to the choice)
    Trial(Option<crate::access::Tier>),
}

impl Next {
    /// As a button carries it (`cfgsk:<word>`)
    fn word(self) -> &'static str {
        match self {
            Next::Buy => "buy",
            Next::Deal => "deal",
            Next::Trial(None) => "trial",
            Next::Trial(Some(t)) => t.as_str(),
        }
    }

    fn read(word: &str) -> Next {
        match word {
            "deal" => Next::Deal,
            "trial" => Next::Trial(None),
            w => crate::access::Tier::parse(w).map_or(Next::Buy, |t| Next::Trial(Some(t))),
        }
    }
}

/// A started purchase: what is bought, for which account, with which code
#[derive(Clone)]
struct Pending {
    plan: i64,
    /// "new" | "renew" | "upgrade"
    kind: &'static str,
    /// the account a renewal or an upgrade is for
    target: i64,
    code: String,
    pct: i64,
    /// when it was last changed: an entry left for a day is dropped
    at: i64,
}

impl Default for Pending {
    fn default() -> Self {
        Pending {
            plan: 0,
            kind: "new",
            target: 0,
            code: String::new(),
            pct: 0,
            at: now(),
        }
    }
}

impl Pending {
    fn renew(target: i64) -> Self {
        Pending {
            kind: "renew",
            target,
            ..Default::default()
        }
    }
}

/// A purchase as the customer was told to pay for it: a price that changed meanwhile never changes what a receipt is for
#[derive(Clone)]
struct Quoted {
    pe: Pending,
    toman: i64,
    deal: Deal,
    at: i64,
}

/// How long a started purchase is kept without any change
const PEND_TTL: i64 = 86_400;
/// Seconds an answered tap is remembered (Telegram stops taking answers to a tap well before)
const ANSWER_KEEP: i64 = 600;

const SALES_CLOSED: &str = "⛔️ <b>فروش موقتاً بسته است</b>\n\n▫️ به‌زودی دوباره باز می‌شود.";

pub struct Bot {
    app: Arc<App>,
    token: String,
    admins: Vec<i64>,
    http: reqwest::Client,
    /// Telegram Bot API address (a local fake one in the tests)
    api: String,
    waits: Mutex<HashMap<i64, Wait>>,
    pend: Mutex<HashMap<i64, Pending>>,
    /// a gift or a code an admin is putting together (`gift.rs`)
    drafts: Mutex<HashMap<i64, Draft>>,
    /// callback queries already answered: Telegram takes only the first answer of each
    /// (with when, so an id a panicked handler or a late answer left behind is dropped after `ANSWER_KEEP`)
    answered: Mutex<HashMap<String, i64>>,
    /// each admin's copy of an order's receipt, so a decision shows on every copy (lost on restart: then only the copy
    /// that was tapped changes)
    order_msgs: Mutex<HashMap<i64, Vec<ReceiptCopy>>>,
    /// customers seen in the required channel, until when (asked again after 10 minutes)
    members: Mutex<HashMap<i64, i64>>,
    /// the bot's @username (asked from Telegram once)
    me_name: Mutex<String>,
    /// each chat's current menu message («screen»): the next menu replaces it, so a purchase reads as one page
    /// that changes step by step instead of a pile of old menus. Never a message that delivered something.
    screens: Mutex<HashMap<i64, i64>>,
}

/// One admin's copy of an order receipt: (chat, message, is a photo, text)
type ReceiptCopy = (i64, i64, bool, String);

/// Rows of buttons: (text, what it does; see `ik`)
type Kb = Vec<Vec<(String, String)>>;

/// Telegram's own address
const TELEGRAM: &str = "https://api.telegram.org";

/// The bot that is running (polling Telegram), for the mini app: a purchase must go to its pending list
fn running_slot() -> &'static Mutex<Option<Arc<Bot>>> {
    static R: std::sync::OnceLock<Mutex<Option<Arc<Bot>>>> = std::sync::OnceLock::new();
    R.get_or_init(|| Mutex::new(None))
}

pub fn running() -> Option<Arc<Bot>> {
    running_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Bot token: panel setting first, then install-time env
pub fn bot_token(app: &App) -> String {
    let t = app.db.get("bot_token");
    if t.is_empty() {
        app.env.get("BOT_TOKEN").cloned().unwrap_or_default()
    } else {
        t
    }
}

pub fn bot_admins_raw(app: &App) -> String {
    let a = app.db.get("bot_admins");
    if a.is_empty() {
        app.env.get("BOT_ADMINS").cloned().unwrap_or_default()
    } else {
        a
    }
}

impl Bot {
    pub fn new(app: Arc<App>) -> Option<Arc<Bot>> {
        let token = bot_token(&app);
        if token.is_empty() {
            return None;
        }
        let admins = bot_admins_raw(&app)
            .split(',')
            .filter_map(|x| x.trim().parse().ok())
            .collect();
        Some(Arc::new(Bot::with(app, token, admins, TELEGRAM.into())))
    }

    fn with(app: Arc<App>, token: String, admins: Vec<i64>, api: String) -> Bot {
        Bot {
            app,
            token,
            admins,
            // a timeout on every call: one hung connection to Telegram (common on filtered networks) froze the bot until
            // a restart. Above the 30 s long poll; uploads set their own, longer one.
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(75))
                .connect_timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_default(),
            api,
            waits: Default::default(),
            pend: Default::default(),
            drafts: Default::default(),
            answered: Default::default(),
            order_msgs: Default::default(),
            members: Default::default(),
            me_name: Default::default(),
            screens: Default::default(),
        }
    }

    fn db(&self) -> &crate::db::Db {
        &self.app.db
    }

    fn admin(&self, id: i64) -> bool {
        self.admins.contains(&id)
    }

    /// The next message of `uid` is for `w`
    fn ask(&self, uid: i64, w: Wait) {
        self.waits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(uid, w);
    }

    /// What the message of `uid` was asked for (taken: the one after it is for nothing)
    fn asked(&self, uid: i64) -> Option<Wait> {
        self.waits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&uid)
    }

    /// The purchase `uid` has open
    fn pending(&self, uid: i64) -> Pending {
        self.pend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&uid)
            .cloned()
            .unwrap_or_default()
    }

    fn set_pending(&self, uid: i64, pe: Pending) {
        self.pend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(uid, pe);
    }

    /// An account that is this person's own (an admin's: any)
    fn account(&self, uid: i64, id: i64) -> Option<User> {
        self.db()
            .user(id)
            .filter(|u| u.tg_id == uid || self.admin(uid))
    }

    /// The servers hear of a change of the accounts, beside what goes on here
    fn resync(&self) {
        let app = self.app.clone();
        tokio::spawn(async move { sync::sync_all(&app).await });
    }

    /// One customer's pace: at most 20 taps or messages in 10 seconds (a flood is dropped, so one person cannot
    /// make the bot reach Telegram's own limit and leave everyone else waiting); admins and payments are never held
    fn flood(&self, u: &Value) -> Option<(i64, String)> {
        let (uid, qid) = if u["callback_query"].is_object() {
            (
                u["callback_query"]["from"]["id"].as_i64().unwrap_or(0),
                u["callback_query"]["id"].as_str().unwrap_or("").to_string(),
            )
        } else if u["message"].is_object() && !u["message"]["successful_payment"].is_object() {
            (
                u["message"]["from"]["id"].as_i64().unwrap_or(0),
                String::new(),
            )
        } else {
            return None;
        };
        if uid == 0 || self.admin(uid) || crate::limit::hit("bot", &uid.to_string(), 20, 10) {
            return None;
        }
        Some((uid, qid))
    }

    pub async fn run(self: Arc<Self>) {
        crate::shop::curated_once(self.db());
        // the bot's own username for invite links, asked once now (and kept)
        self.my_username().await;
        let me3 = self.clone();
        tokio::spawn(async move { me3.ton_watch().await });
        *running_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(self.clone());
        // the chat's menu button opens the mini app (an admin can switch it off: mini_menu = 0)
        let mini = crate::miniapp::url(&self.app);
        if mini.starts_with("https://") && self.db().get("mini_menu") != "0" {
            self.best_effort("setChatMenuButton", json!({"menu_button": {"type": "web_app", "text": MENU_NEW, "web_app": {"url": mini}}})).await;
        }
        let me = self.clone();
        tokio::spawn(async move { me.background().await });
        let mut offset = 0i64;
        loop {
            // paused, or the panel is being moved (the messages wait at Telegram for the new panel)
            if self.db().on("bot_paused") || crate::migrate::frozen() {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                continue;
            }
            let res = self.call_res("getUpdates", json!({"offset": offset, "timeout": 30, "allowed_updates": ["message", "callback_query", "pre_checkout_query"]})).await;
            match &res {
                Ok(_) => {
                    self.app
                        .bot_alive
                        .store(now(), std::sync::atomic::Ordering::Relaxed);
                    self.set_poll_error("");
                }
                Err(e) => {
                    self.set_poll_error(e);
                    // a webhook left on this token (it was used by another panel or service) blocks getUpdates
                    if e.contains("webhook is active") {
                        self.best_effort("deleteWebhook", json!({"drop_pending_updates": false}))
                            .await;
                    }
                }
            }
            let up = res.ok();
            let Some(Value::Array(list)) = up else {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                continue;
            };
            // frozen during that long poll: these are left at Telegram (the offset does not move on), the
            // new panel reads them
            if crate::migrate::frozen() {
                continue;
            }
            for u in list {
                offset = u["update_id"].as_i64().unwrap_or(offset) + 1;
                let me = self.clone();
                // too fast: a tap gets a short «slow down», a message is dropped
                if let Some((_, qid)) = self.flood(&u) {
                    if !qid.is_empty() {
                        tokio::spawn(async move {
                            me.answer(&qid, "⏳ چند ثانیه صبر کنید.", false).await
                        });
                    }
                    continue;
                }
                tokio::spawn(async move {
                    if u["callback_query"].is_object() {
                        me.on_callback(&u["callback_query"]).await;
                    } else if u["pre_checkout_query"].is_object() {
                        me.on_pre_checkout(&u["pre_checkout_query"]).await;
                    } else if u["message"]["successful_payment"].is_object() {
                        me.on_stars_paid(&u["message"]).await;
                    } else if u["message"].is_object() {
                        me.on_message(&u["message"]).await;
                    }
                });
            }
        }
    }

    /// The customer's row, written or refreshed; true only for the call that made it (a newcomer, decided by the
    /// insert itself: two messages at once never both count as new)
    fn touch(&self, uid: i64, from: &Value, ref_by: i64) -> bool {
        let name = from["first_name"].as_str().unwrap_or("");
        let lname = from["last_name"].as_str().unwrap_or("");
        let uname = from["username"].as_str().unwrap_or("");
        match self.db().exec("INSERT OR IGNORE INTO bot_users(tg_id,name,joined,ref_by,lname,uname) VALUES(?1,?2,?3,?4,?5,?6)",
            &[&uid, &name, &now(), &ref_by, &lname, &uname]) {
            Ok(1) => true,
            Ok(_) => {
                self.note_write("a customer's row not refreshed", "UPDATE bot_users SET name=?1, lname=?2, uname=?3, blocked=0 WHERE tg_id=?4", &[&name, &lname, &uname, &uid]);
                false
            }
            Err(e) => {
                eprintln!("bot: a customer's row not written: {}", e);
                false
            }
        }
    }
}
