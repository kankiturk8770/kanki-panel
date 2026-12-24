use super::*;

/// One thing of a message on a line of its own: «▫️ حجم: 30 گیگ» (the value bold; both are HTML, escaped by the caller)
pub(crate) fn fact(name: &str, value: &str) -> String {
    format!("▫️ {}: <b>{}</b>", name, value)
}

/// A setting's value for the admin, «—» when it is empty
pub(super) fn or_dash(v: &str) -> String {
    match v.trim() {
        "" => "—".into(),
        v => esc(v),
    }
}

/// 4.2: a message as every page of the bot is laid out: a bold title, then its parts, an empty line between them (an
/// empty part is left out)
pub(crate) fn page(title: &str, parts: &[&str]) -> String {
    let mut t = format!("<b>{}</b>", title);
    for p in parts.iter().filter(|p| !p.trim().is_empty()) {
        t.push_str("\n\n");
        t.push_str(p);
    }
    t
}

/// A number typed by an admin («120,000» too): finite and within [lo, hi], else None (never a default in its place)
pub(super) fn bounded(s: &str, lo: f64, hi: f64) -> Option<f64> {
    s.trim()
        .replace(',', "")
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite() && (lo..=hi).contains(x))
}

/// A download link an admin set, only when it is a plain https URL with a host (no spaces, quotes or control
/// characters: it goes into a button)
pub(super) fn https_link(s: &str) -> Option<String> {
    let l = s.trim();
    let rest = l.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let ok = l.len() <= 512
        && !host.is_empty()
        && !host.contains('@')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
        && l.chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '<' | '>' | '\\' | '`'));
    ok.then(|| l.to_string())
}

/// The welcome (/start and the main menu), short enough for one phone screen; `{brand}` is the brand name (setting
/// `brand_name`), `{locations}` the countries of the servers that serve customers now («هلند، سوئد و ترکیه»)
pub(super) const WELCOME: &str = "⚡ <b>به {brand} خوش آمدید</b>\nدسترسی آزاد، پایدار و بدون افت سرعت؛ طراحی‌شده برای شرایط اینترنت ایران.\n\n🔹 <b>اپلیکیشن اختصاصی تک‌کلیک</b> (اندروید و ویندوز)\n🔹 <b>سرویس‌های \u{2066}V2Ray\u{2069} و \u{2066}Amnezia\u{2069}</b> (قابل استفاده روی آیفون و همه‌ی دستگاه‌ها)\n🔹 <b>سرورهای اختصاصی و خلوت</b> در {locations}\n🔹 <b>تحویل آنی و خودکار</b> بلافاصله پس از پرداخت\n\n👇 برای شروع، یکی از گزینه‌های زیر را انتخاب کنید:";

/// The brand name when the admin set none
pub(crate) const BRAND_DEFAULT: &str = "Kanki VPN";

/// Messages the admin can rewrite from the bot: (setting key, default, title). HTML (<b>, <i>, <code>) is allowed.
pub(super) const TEXTS: &[(&str, &str, &str)] = &[
    ("welcome", WELCOME, "پیام خوش‌آمد (منوی اصلی)"),
    (
        "txt_menu",
        "👇 یکی از گزینه‌های زیر را انتخاب کنید:",
        "جواب پیام‌های بی‌ربط",
    ),
    ("txt_cats", BUY_HEAD, "بالای صفحه‌ی خرید"),
    (
        "txt_trial_ready",
        "🎁 <b>تست رایگان شما آماده است</b>",
        "بالای پیام اکانت تست",
    ),
    (
        "txt_bought",
        "✅ <b>خرید شما انجام شد</b>",
        "بالای پیام بعد از خرید",
    ),
    (
        "txt_renewed",
        "✅ <b>تمدید شما انجام شد</b>",
        "بالای پیام بعد از تمدید",
    ),
    (
        "txt_cfg",
        "👇 دستگاه خود را انتخاب کنید:",
        "پایین پیام اشتراک",
    ),
    (
        "txt_app",
        "🔑 پس از نصب، کافی است کد فعال‌سازی سرویس خود (کد ورود) را وارد کنید و با یک کلیک متصل شوید.",
        "زیر لینک دانلود اپ",
    ),
    (
        "txt_guides",
        "🎬 <b>آموزش‌های ویدیویی</b>\n\n👇 آموزش مورد نظرتان را انتخاب کنید:",
        "بالای فهرست آموزش‌ها",
    ),
];

pub(super) fn is_text_key(k: &str) -> bool {
    TEXTS.iter().any(|t| t.0 == k)
}

/// U+200F RIGHT-TO-LEFT MARK
pub(super) const RLM: char = '\u{200F}';

/// Whether `c` is a letter of the Persian / Arabic script
pub(super) fn persian_char(c: char) -> bool {
    matches!(c as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
}

/// Every line of an HTML message that holds Persian starts right to left (3.66). Telegram takes a line's
/// direction from its first letter, so `1️⃣ v2rayNG رو نصب کنید.` was laid out left to right and its period
/// jumped to the start. A RIGHT-TO-LEFT MARK in front of such a line fixes it; it sits outside every tag, so
/// what a tap on a `<code>` copies is unchanged. Lines in `<pre>` (copied whole) and lines without Persian (a
/// link alone) are left as they are; a line already marked is not marked twice.
pub(crate) fn rtl_lines(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + 64);
    let mut in_pre = false;
    for (i, line) in html.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let starts_pre = line.contains("<pre");
        let mark =
            !in_pre && !starts_pre && !line.starts_with(RLM) && line.chars().any(persian_char);
        // a line that opens a quote box: the mark goes inside the box (before its first letter), not before it
        let quote = line
            .strip_prefix("<blockquote")
            .and_then(|r| r.find('>').map(|i| "<blockquote".len() + i + 1));
        match quote {
            Some(at) if mark => {
                out.push_str(&line[..at]);
                if !line[at..].starts_with(RLM) {
                    out.push(RLM);
                }
                out.push_str(&line[at..]);
            }
            _ => {
                if mark {
                    out.push(RLM);
                }
                out.push_str(line);
            }
        }
        if starts_pre {
            in_pre = true;
        }
        if line.contains("</pre>") {
            in_pre = false;
        }
    }
    out
}

/// 3.74: English digits in everything a customer reads: a message's text or caption, an alert, and the text of
/// every button (what a button copies or opens is left as it is)
pub(crate) fn en_body(body: &mut Value) {
    for k in ["text", "caption"] {
        if let Some(t) = body[k].as_str() {
            if t.chars()
                .any(|c| matches!(c, '\u{06F0}'..='\u{06F9}' | '\u{0660}'..='\u{0669}'))
            {
                body[k] = json!(fa_digits(t));
            }
        }
    }
    for kb in ["inline_keyboard", "keyboard"] {
        // read with `get_mut`: indexing for writing would add an empty `reply_markup` to a message without one
        if let Some(rows) = body
            .get_mut("reply_markup")
            .and_then(|r| r.get_mut(kb))
            .and_then(|k| k.as_array_mut())
        {
            for b in rows.iter_mut().filter_map(|r| r.as_array_mut()).flatten() {
                if let Some(t) = b["text"].as_str() {
                    let t = fa_digits(t);
                    b["text"] = json!(t);
                }
            }
        }
    }
}

/// `rtl_lines` on the text or caption of an HTML Bot API call (plain texts, alerts and the like stay as they are)
pub(super) fn rtl_body(body: &mut Value) {
    if body["parse_mode"].as_str() != Some("HTML") {
        return;
    }
    // Telegram's limits (in characters): a message that would pass them with the marks goes as it was
    for (k, max) in [("text", 4096), ("caption", 1024)] {
        if let Some(t) = body[k].as_str() {
            let fixed = rtl_lines(t);
            if fixed.chars().count() <= max {
                body[k] = json!(fixed);
            }
        }
    }
}

/// "38.2 مگابایت"
pub(super) fn mb(bytes: u64) -> String {
    format!("{} مگابایت", fa_amount(bytes as f64 / 1_000_000.0, 1))
}

/// U+2066 LEFT-TO-RIGHT ISOLATE … U+2069 POP DIRECTIONAL ISOLATE around a left-to-right token (`@support`, `15%`,
/// `0.458 TON`, a link) inside a Persian line, so the line never reverses it (`kanki_support@`, `%15`)
pub(crate) fn ltr(s: &str) -> String {
    format!("\u{2066}{}\u{2069}", s)
}

/// A percent inside Persian text, isolated left to right
pub(super) fn pct_fa(n: i64) -> String {
    ltr(&format!("{}%", n))
}

/// 3.74: every number the bot writes is in English digits (`75,000`, `20 گیگ`, `12.25`): a Persian digit or
/// decimal sign in a text (an admin's own text, an older saved one) becomes its English one
pub(crate) fn fa_digits(s: &str) -> String {
    let cs: Vec<char> = s.chars().collect();
    cs.iter()
        .enumerate()
        .map(|(i, c)| match *c {
            '\u{06F0}'..='\u{06F9}' => char::from(b'0' + (*c as u32 - 0x06F0) as u8),
            '\u{0660}'..='\u{0669}' => char::from(b'0' + (*c as u32 - 0x0660) as u8),
            '\u{066B}'
                if i > 0
                    && cs.get(i + 1).is_some_and(|n| {
                        n.is_ascii_digit() || ('\u{06F0}'..='\u{06F9}').contains(n)
                    }) =>
            {
                '.'
            }
            x => x,
        })
        .collect()
}

/// A number with at most `dec` decimals, trailing zeros (and «.0») dropped: 50.0 → «50», 12.25 → «12.25»
pub(super) fn fa_amount(x: f64, dec: usize) -> String {
    let mut s = format!("{:.*}", dec, if x.is_finite() { x } else { 0.0 });
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

/// A volume in Persian: 50.0 → «50 گیگ», 12.194 → «12.19 گیگ»
pub(crate) fn gb_fa(gb: f64) -> String {
    format!("{} گیگ", fa_amount(gb, 2))
}

/// A price on a plan button: «75,000 ت»
pub(super) fn fa_price(n: i64) -> String {
    format!("{} ت", crate::pay::grouped(n))
}

/// A text for a link's query (a t.me share link)
pub(super) fn url_enc(s: &str) -> String {
    s.bytes()
        .map(|c| {
            if c.is_ascii_alphanumeric() || b"-_.~".contains(&c) {
                (c as char).to_string()
            } else {
                format!("%{:02X}", c)
            }
        })
        .collect()
}

/// Whether `w` is one emoji or symbol (no letter or digit in it): «🌐», «🎛️», «↗»
pub(super) fn icon_word(w: &str) -> bool {
    !w.is_empty() && !w.chars().any(|c| c.is_alphanumeric()) && !w.is_ascii()
}

/// Strictly one icon a button (3.73): «🌐 🎛️ ساخت پلن» → «🎛️ ساخت پلن», «🌐 💎 فروشگاه ↗» → «💎 فروشگاه».
/// The first icon is kept; further leading icons and a trailing arrow are dropped.
pub(crate) fn one_icon(t: &str) -> String {
    let words: Vec<&str> = t.split_whitespace().collect();
    let lead = words.iter().take_while(|w| icon_word(w)).count();
    if lead == words.len() {
        return t.trim().to_string();
    }
    let mut keep: Vec<&str> = vec![];
    if lead > 0 {
        // a web-app button's globe in front of its own icon: the button's own (last) icon stays
        keep.push(words[lead - 1]);
    }
    let mut rest: Vec<&str> = words[lead..].to_vec();
    while rest.len() > 1
        && rest
            .last()
            .is_some_and(|w| matches!(*w, "↗" | "↗️" | "🌐" | "🔗"))
    {
        rest.pop();
    }
    keep.extend(rest);
    keep.join(" ")
}

pub(super) fn toman(n: i64) -> String {
    format!("{} تومان", crate::pay::grouped(n))
}

/// What is left of an account's volume
pub(super) fn left_gb(u: &User) -> String {
    if u.limit_gb > 0.0 {
        gb_fa((u.limit_gb - u.used_gb()).max(0.0))
    } else {
        "نامحدود".into()
    }
}

pub(super) fn state_icon(u: &User) -> &'static str {
    if u.active() {
        "🟢"
    } else {
        "🔴"
    }
}

/// The day an account ends
pub(super) fn expiry_text(u: &User) -> String {
    if u.expires_at > 0 {
        crate::util::fa_datetime(u.expires_at).0
    } else {
        "بدون پایان".into()
    }
}

pub(super) fn left_text(u: &User) -> String {
    if u.expires_at == 0 {
        return "نامحدود".into();
    }
    let s = u.expires_at - now();
    if s <= 0 {
        return "منقضی شده".into();
    }
    let (d, h) = (s / 86400, s % 86400 / 3600);
    if d > 0 && h == 0 {
        format!("{} روز", d)
    } else if d > 0 {
        format!("{} روز و {} ساعت", d, h)
    } else {
        format!("{} ساعت", h)
    }
}

/// A card number as a bank app takes it: its digits only (spaces and dashes of the admin's copy dropped);
/// anything else (an IBAN with letters) stays as typed
pub(super) fn card_digits(s: &str) -> String {
    let t = s.trim();
    if t.chars()
        .all(|c| c.is_ascii_digit() || c == ' ' || c == '-')
    {
        t.chars().filter(|c| c.is_ascii_digit()).collect()
    } else {
        t.to_string()
    }
}

/// The brand customers see (setting `brand_name`), HTML-escaped; a Latin name isolated, so a Persian line never turns it
pub(crate) fn brand_of(db: &crate::db::Db) -> String {
    let b = brand_raw(db);
    if b.is_ascii() {
        ltr(&esc(&b))
    } else {
        esc(&b)
    }
}

/// A Telegram bot username as getMe gives it (5–32 of `[A-Za-z0-9_]`)
pub(super) fn valid_bot_name(s: &str) -> bool {
    (5..=32).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// The brand as typed (plain text: an invoice title), at most 32 characters
pub(crate) fn brand_raw(db: &crate::db::Db) -> String {
    // read on every message: kept while the database is unchanged (an admin's new name is seen at once)
    db.memo("bot_brand", crate::db::MEMO_TTL, || brand_now(db))
}

pub(super) fn brand_now(db: &crate::db::Db) -> String {
    let b = db.get("brand_name");
    let b = b.trim();
    let b = if b.is_empty() { BRAND_DEFAULT } else { b };
    b.chars().filter(|c| !c.is_control()).take(32).collect()
}

/// «هلند، سوئد و ترکیه»
pub(super) fn and_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} و {}", first.join("، "), last),
    }
}

/// `{locations}` in a text; without a server the words «در {locations}» go with it
fn with_locations(t: &str, list: &str) -> String {
    if list.is_empty() {
        t.replace(" در {locations}", "").replace("{locations}", "")
    } else {
        t.replace("{locations}", list)
    }
}

impl Bot {
    /// Text of a customer button (the admin's own text, or the default).
    pub(super) fn bt(&self, k: &str) -> String {
        let v = self.db().get(&format!("btn_{}", k));
        if !v.trim().is_empty() {
            return v;
        }
        BTNS.iter()
            .find(|t| t.0 == k)
            .map(|t| t.1.to_string())
            .unwrap_or_else(|| k.to_string())
    }

    /// A message text (the admin's own text, or the default); `{brand}` is the brand name and `{locations}` the
    /// countries served now
    pub(super) fn tx(&self, k: &str) -> String {
        let v = self.db().get(k);
        let t = if !v.trim().is_empty() {
            v
        } else {
            TEXTS
                .iter()
                .find(|t| t.0 == k)
                .map(|t| t.1.to_string())
                .unwrap_or_default()
        };
        let t = t.replace("{brand}", &self.brand());
        if t.contains("{locations}") {
            with_locations(&t, &self.locations())
        } else {
            t
        }
    }

    /// The countries customers can connect to now, over every tier: «هلند، سوئد و ترکیه» ("" while no server is up)
    fn locations(&self) -> String {
        let mut names: Vec<String> = vec![];
        for t in crate::access::TIERS {
            for (_, _, n) in crate::api::tier_locations(&self.app, *t) {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
        and_list(&names)
    }

    /// The brand customers see (setting `brand_name`), HTML-escaped
    pub(crate) fn brand(&self) -> String {
        brand_of(self.db())
    }
}
