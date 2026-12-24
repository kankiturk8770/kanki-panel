use super::*;

pub(super) fn b(t: &str, d: &str) -> (String, String) {
    (t.to_string(), d.to_string())
}

/// Every customer-facing button whose text the admin can change from the bot: (key, default text, where it shows).
/// The text is kept in the setting `btn_<key>`; an empty setting means the default.
pub(crate) const BTNS: &[(&str, &str, &str)] = &[
    ("buy", "⚡ خرید اشتراک جدید", "منوی اصلی"),
    ("trial", "🎁 دریافت تست رایگان", "منوی اصلی"),
    ("my", "👤 سرویس‌های من و تمدید", "منوی اصلی"),
    ("guide", "📚 مرکز آموزش و دانلود اپ‌ها", "منوی اصلی"),
    ("ref", "💎 دعوت دوستان (حجم رایگان)", "منوی اصلی"),
    (
        "mini",
        "✨ پنل گرافیکی (\u{2066}My Kanki\u{2069})",
        "منوی اصلی (مینی‌اپ)",
    ),
    ("support", "🎧 پشتیبانی آنلاین", "منوی اصلی"),
    (
        "guide_upd",
        "🔄 آموزش آپدیت ساب‌لینک",
        "زیر پیام همگانی (اختیاری)",
    ),
    ("app", "📱 دانلود اپلیکیشن", "زیر پیام اشتراک"),
    (
        "guide_acc",
        "🎬 آموزش ویدیویی",
        "زیر پیام اشتراک و دانلود اپ",
    ),
    (
        "cfg_w",
        "📥 فایل‌های \u{2066}WireGuard\u{2069}",
        "زیر پیام اشتراک",
    ),
    (
        "cfg_a",
        "📥 فایل‌های \u{2066}AmneziaWG\u{2069}",
        "زیر پیام اشتراک",
    ),
    (
        "amz",
        "📦 بکاپ \u{2066}AmneziaVPN\u{2069}",
        "زیر پیام اشتراک",
    ),
    ("miniapp", "👤 پنل کاربری", "زیر پیام اشتراک"),
    (
        "shop",
        "🎛️ پلن دلخواه",
        "داخل هر دسته‌ی پلن (خرید از مینی‌اپ)",
    ),
    (
        "shop_all",
        "✨ خرید گرافیکی و ساخت پلن دلخواه (وب‌اپ)",
        "صفحه‌ی خرید اشتراک",
    ),
    ("renew_this", "🔄 تمدید اشتراک", "زیر پیام اشتراک"),
    ("disc", "🎟 کد تخفیف دارم", "صفحه‌ی پرداخت"),
    ("pay_card", "💳 کارت به کارت", "صفحه‌ی پرداخت"),
    ("pay_ton", "💎 پرداخت \u{2066}TON\u{2069}", "صفحه‌ی پرداخت"),
    ("pay_stars", "⭐️ استارز تلگرام", "صفحه‌ی پرداخت"),
    ("back", "↩️ بازگشت", "همه‌ی صفحه‌ها"),
    (
        "home",
        "🔙 بازگشت به منوی اصلی",
        "بعد از خرید و زیر آموزش‌ها",
    ),
];

/// Buttons of the main menu, in order; each one can also be hidden (`hide_<key>` = 1).
pub(crate) const MAIN_BTNS: &[&str] = &["buy", "trial", "my", "guide", "ref", "mini", "support"];

/// How they stand: the block's buttons, and how many a row
pub(super) const HOME: &[(&[&str], usize)] = &[
    (&["buy"], 1),
    (&["trial", "my"], 2),
    (&["guide", "ref"], 2),
    (&["mini", "support"], 2),
];

/// Whether a tap on `d` opens a page of the menu (and not something of its own, like a config)
pub(super) fn opens_page(d: &str) -> bool {
    d == "home"
        || MAIN_BTNS.contains(&d)
        || ["acc:", "ed:"].iter().any(|p| d.starts_with(p))
        // the menu's buttons before 4.6, in messages sent then
        || ["app", "renew"].contains(&d)
}

/// In front of a button's data: its page is a new message, and the message it stands under stays (a message to all)
pub(super) const AS_NEW: &str = "new:";

/// In front of a button's data: the way back from a page the customer opened, in the same message even when that page
/// shows a link (it is always there again in the menu)
pub(super) const IN_PLACE: &str = "back:";

/// A message Telegram cannot turn into a text: a file, a picture or a video
pub(super) fn is_media(m: &Value) -> bool {
    ["document", "photo", "video", "animation"]
        .iter()
        .any(|k| m.get(*k).is_some())
}

/// A message that must never be edited into a menu: a file, a picture or video, or a text with a config or a
/// subscription link in it (what the customer bought)
pub(super) fn keeps(m: &Value) -> bool {
    let t = m["text"].as_str().or_else(|| m["caption"].as_str());
    is_media(m) || has_config(t.unwrap_or(""))
}

/// A text that hands the customer something to keep: a subscription link, a config (`vless://`, `vpn://`, …), the code
/// of the app. A plain web address (the invite link, a download) is not one.
pub(super) fn has_config(t: &str) -> bool {
    ["/sub/", "[Interface]", "کد ورود اپلیکیشن"]
        .iter()
        .any(|x| t.contains(x))
        || t.match_indices("://")
            .any(|(at, _)| !["http", "https"].iter().any(|web| t[..at].ends_with(web)))
}

/// The longest text a `copy_text` button may carry (Bot API: 1–256 characters)
pub(super) const COPY_MAX: usize = 256;

pub(super) fn ik(rows: Kb) -> Value {
    let r: Vec<Vec<Value>> = rows
        .into_iter()
        .map(|row| {
            row.into_iter()
                .filter_map(|(t, d)| {
                    let t = one_icon(&t);
                    Some(if let Some(v) = d.strip_prefix("copy:") {
                        // "copy:<text>": Telegram's own one-tap copy button (Bot API 7.11); a text it cannot carry is not sent
                        let n = v.chars().count();
                        if n == 0 || n > COPY_MAX {
                            return None;
                        }
                        json!({"text": t, "copy_text": {"text": v}})
                    } else if let Some(u) = d.strip_prefix("url:") {
                        json!({"text": t, "url": u})
                    } else if let Some((st, data)) =
                        d.strip_prefix('@').and_then(|r| r.split_once('@'))
                    {
                        // "@<colour>@<data>": a button with its own colour (paint() leaves it)
                        json!({"text": t, "callback_data": data, "style": st})
                    } else if let Some(r) = d.strip_prefix("webapp:") {
                        // "webapp:<colour key>:<url>": the key is read by paint() and not sent
                        let (k, u) = r.split_once(':').unwrap_or(("miniapp", r));
                        json!({"text": t, "web_app": {"url": u}, "_k": k})
                    } else {
                        json!({"text": t, "callback_data": d})
                    })
                })
                .collect::<Vec<Value>>()
        })
        // a row left empty on purpose (a button only shown sometimes) is not sent: Telegram refuses empty rows
        .filter(|row| !row.is_empty())
        .collect();
    json!({ "inline_keyboard": r })
}

/// The chat's menu button (it opens the mini app): for a customer with a working account, and for everyone else.
/// Short on purpose: the button sits beside the message box and a long text left no room to type.
/// In English: Telegram (Android) left a short Persian text on this button blank.
pub(super) const MENU_MINE: &str = "My Kanki 👤";

pub(super) const MENU_NEW: &str = "Kanki 🚀";

/// Buttons in rows of `cols` (the last row may be shorter)
pub(super) fn grid(items: Vec<(String, String)>, cols: usize) -> Kb {
    items.chunks(cols.max(1)).map(|c| c.to_vec()).collect()
}

/// The three colours Telegram has for a button (besides its own plain one). 4.2: a keyboard reads from the top: green
/// goes on (buy, renew, pay, copy), blue is looked at (services, apps, files, support), red ends it (back); a row has
/// one colour, so nothing looks like a chessboard
pub(super) const GREEN: &str = "success";

pub(super) const BLUE: &str = "primary";

pub(super) const RED: &str = "danger";

/// The keys a button colour can be set for (setting `bst_<key>`), and the colour each has by default
pub const STYLE_KEYS: &[(&str, &str)] = &[
    ("buy", GREEN),
    ("trial", GREEN),
    ("my", BLUE),
    ("app", BLUE),
    ("guide", BLUE),
    ("ref", BLUE),
    ("mini", BLUE),
    ("support", BLUE),
    ("renew_this", GREEN),
    ("plan", GREEN),
    ("pay", GREEN),
    ("copy", GREEN),
    ("disc", BLUE),
    ("shop", BLUE),
    ("miniapp", BLUE),
    ("amz", GREEN),
    ("cfg", BLUE),
    ("back", RED),
];

impl Bot {
    /// Button colours (Telegram 9.4+, older apps show plain buttons): each customer button gets the colour
    /// the admin chose (`bst_<key>`) or its default; an approval and a new thing green, a rejection and a removal red; any other button of the admin blue.
    /// A row has one colour (only an approval or a removal keeps its own in it).
    /// With `icons`, a button whose text is one of the bot's own (`BTNS`) also gets the premium emoji the admin
    /// set for it (`buttons::icons`) in place of its plain one.
    pub(super) fn paint(&self, body: &mut Value, icons: bool) {
        // looked up without `body["reply_markup"]`: indexing a JSON value for writing adds the key, and every
        // message without buttons went out with reply_markup {"inline_keyboard": null}, which is not a keyboard
        let Some(rows) = body
            .get_mut("reply_markup")
            .and_then(|r| r.get_mut("inline_keyboard"))
            .and_then(|k| k.as_array_mut())
        else {
            return;
        };
        // text of the button → its premium emoji (one settings read per message, and only when any is set)
        let by_text: HashMap<String, String> = if icons {
            crate::buttons::icons(self.db())
                .into_iter()
                .map(|(k, id)| (self.bt(&k), id))
                .collect()
        } else {
            HashMap::new()
        };
        for row in rows.iter_mut() {
            let Some(row) = row.as_array_mut() else {
                continue;
            };
            // a premium emoji only when every button of the row has one: a row of mixed icons and plain emoji
            // looks crooked, so then every button keeps its plain (standard) emoji
            let whole = !by_text.is_empty()
                && row.iter().all(|btn| {
                    btn["text"]
                        .as_str()
                        .is_some_and(|t| by_text.contains_key(t))
                });
            // the way back is known by its words: many pages lead to many places with it
            let ends = [self.bt("back"), self.bt("home")];
            let mut own = false;
            let mut tone = String::new();
            for btn in row.iter_mut() {
                let words = btn["text"].as_str().unwrap_or("").to_string();
                if let Some(id) = btn["text"]
                    .as_str()
                    .and_then(|t| by_text.get(t))
                    .filter(|_| whole)
                {
                    let plain =
                        crate::buttons::without_lead_emoji(btn["text"].as_str().unwrap_or(""));
                    btn["icon_custom_emoji_id"] = json!(id);
                    btn["text"] = json!(plain);
                }
                if btn.get("style").is_some() {
                    if let Some(o) = btn.as_object_mut() {
                        o.remove("_k");
                    }
                    own = true;
                    continue;
                }
                let data = btn["callback_data"].as_str().unwrap_or("").to_string();
                own |= data.starts_with("ap:") || data.starts_with("rj:") || words.starts_with('🗑');
                let key = btn
                    .as_object_mut()
                    .and_then(|o| o.remove("_k"))
                    .and_then(|k| k.as_str().map(|s| s.to_string()));
                let style = if ends.contains(&words) || words.starts_with(['⬅', '↩', '🔙']) {
                    self.style_of("back")
                } else if words.starts_with('🗑') {
                    RED.to_string()
                } else if words.starts_with('➕') {
                    GREEN.to_string()
                } else if let Some(k) = key {
                    self.style_of(&k)
                } else if btn.get("copy_text").is_some() {
                    self.style_of("copy")
                } else if btn.get("url").is_some() {
                    BLUE.to_string()
                } else {
                    self.style_for(&data)
                };
                if tone.is_empty() {
                    tone = style.clone();
                }
                if !style.is_empty() {
                    btn["style"] = json!(style);
                }
            }
            // one row, one colour: its first button's (approve and reject, and a row with colours of its own, stay)
            if !own && !tone.is_empty() {
                for btn in row.iter_mut() {
                    btn["style"] = json!(tone);
                }
            }
        }
    }

    /// The colour of a customer button key: the admin's, else the default ("" = none)
    pub(super) fn style_of(&self, key: &str) -> String {
        let v = self.db().get(&format!("bst_{}", key));
        let v = v.trim();
        if ["success", "primary", "danger"].contains(&v) {
            return v.to_string();
        }
        if v == "none" {
            return String::new();
        }
        STYLE_KEYS
            .iter()
            .find(|x| x.0 == key)
            .map(|x| x.1.to_string())
            .unwrap_or_default()
    }

    pub(super) fn style_for(&self, data: &str) -> String {
        let data = [AS_NEW, IN_PLACE]
            .iter()
            .find_map(|p| data.strip_prefix(p))
            .unwrap_or(data);
        let (head, rest) = data.split_once(':').unwrap_or((data, ""));
        match head {
            "ap" => "success".into(),
            "rj" => "danger".into(),
            "pl" | "psv" | "upq" | "upg" => self.style_of("plan"),
            "tchk" => self.style_of("pay"),
            "rbk" => self.style_of("renew_this"),
            "acc" => self.style_of("my"),
            "hw" | "apk" | "gd" | "guide1" | "ed" => self.style_of("guide"),
            "cfgsk" => self.style_of("buy"),
            "pay" => self.style_of("pay"),
            "rnw" => self.style_of("renew_this"),
            "amz" | "amp" => self.style_of("amz"),
            "cfg" => self.style_of("cfg"),
            "app2" => self.style_of("app"),
            "renew" => self.style_of("renew_this"),
            k if rest.is_empty() && STYLE_KEYS.iter().any(|x| x.0 == k) => self.style_of(k),
            _ => BLUE.to_string(),
        }
    }

    pub(super) fn home_kb(&self, uid: i64) -> Value {
        // what goes on (green), then what is looked at and who helps (blue): a hidden button leaves no gap in its row
        let mini = crate::miniapp::url(&self.app);
        let shown = |keys: &[&str]| -> Vec<(String, String)> {
            keys.iter()
                .filter(|k| !self.db().on(&format!("hide_{}", k)))
                // Telegram opens a mini app only over https
                .filter(|k| **k != "mini" || mini.starts_with("https://"))
                .map(|k| match *k {
                    "mini" => b(&self.bt(k), &format!("webapp:mini:{}", mini)),
                    k => b(&self.bt(k), k),
                })
                .collect()
        };
        let mut rows: Kb = vec![];
        for (keys, cols) in HOME {
            rows.extend(grid(shown(keys), *cols));
        }
        if self.admin(uid) {
            rows.push(vec![b("⚙️ پنل مدیریت", "adm")]);
        }
        ik(rows)
    }
}
