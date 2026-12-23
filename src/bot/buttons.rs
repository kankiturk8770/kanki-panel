//! Button manager of the sales bot (3.34): the text, the premium emoji and the colour of every customer button.
//!
//! - text: `btn_<key>` (empty = the default in `bot::BTNS`)
//! - premium emoji: the setting `btn_icons`, JSON {key: custom emoji id}. Telegram (Bot API 9.4) shows it before the
//!   button's text when the bot's owner has Telegram Premium (or the bot bought a Fragment username); the button's own
//!   plain emoji is then dropped, so the two do not sit side by side.
//! - colour: `bst_<style key>` (several buttons can share one, as every payment button shares «pay»)
//!
//! The panel's bot page and the bot's own admin menu both edit the same settings.

use crate::db::Db;
use serde_json::Value;
use std::collections::HashMap;

/// The custom emoji of each button key
pub fn icons(db: &Db) -> HashMap<String, String> {
    serde_json::from_str::<HashMap<String, String>>(&db.get("btn_icons")).unwrap_or_default()
}

/// One writer at a time for `btn_icons`: it is read, changed and written back whole, so the bot's admin menu and
/// the panel (or two panel tabs) saving together would otherwise drop each other's change
static ICONS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn icons_lock() -> std::sync::MutexGuard<'static, ()> {
    ICONS.lock().unwrap_or_else(|e| e.into_inner())
}

fn store_icons(db: &Db, m: &HashMap<String, String>) {
    let o: serde_json::Map<String, Value> = m
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    db.set("btn_icons", &Value::Object(o).to_string());
}

pub fn set_icon(db: &Db, key: &str, id: Option<&str>) {
    let _held = icons_lock();
    let mut m = icons(db);
    match id {
        Some(i) if valid_id(i) => {
            m.insert(key.to_string(), i.to_string());
        }
        _ => {
            m.remove(key);
        }
    }
    store_icons(db, &m);
}

/// A custom emoji id is a plain number (Telegram's are about 19 digits)
pub fn valid_id(id: &str) -> bool {
    (5..=24).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_digit())
}

/// The colour setting a button key uses, if it has one
pub fn style_key(k: &str) -> Option<&'static str> {
    if let Some(s) = crate::bot::STYLE_KEYS.iter().find(|x| x.0 == k) {
        return Some(s.0);
    }
    if k.starts_with("pay_") {
        return Some("pay");
    }
    if k.starts_with("cfg_") {
        return Some("cfg");
    }
    None
}

/// "🛒 خرید اشتراک" → "خرید اشتراک": the plain emoji (or symbol) a button starts with, when a premium one takes its place
pub fn without_lead_emoji(t: &str) -> String {
    match t.trim().split_once(' ') {
        Some((first, rest))
            if !first.is_empty()
                && !first.chars().any(|c| c.is_alphanumeric())
                && !rest.trim().is_empty() =>
        {
            rest.trim().to_string()
        }
        _ => t.to_string(),
    }
}

/// The first custom (premium) emoji of a message: its id and its place in the text (UTF-16 offset, length)
pub fn first_custom(m: &Value) -> Option<(String, usize, usize)> {
    let ents = m["entities"]
        .as_array()
        .or_else(|| m["caption_entities"].as_array())?;
    ents.iter()
        .find(|e| e["type"] == "custom_emoji")
        .and_then(|e| {
            let id = e["custom_emoji_id"].as_str()?.to_string();
            Some((
                id,
                e["offset"].as_u64()? as usize,
                e["length"].as_u64()? as usize,
            ))
        })
}

/// The admin's text with its premium emoji kept: each custom emoji becomes <tg-emoji emoji-id="…">x</tg-emoji>
/// (the bot sends HTML). Telegram counts entity offsets in UTF-16 units.
pub fn keep_custom_emoji(text: &str, m: &Value) -> String {
    let Some(ents) = m["entities"].as_array() else {
        return text.to_string();
    };
    let mut ce: Vec<(usize, usize, String)> = ents
        .iter()
        .filter(|e| e["type"] == "custom_emoji")
        .filter_map(|e| {
            let id = e["custom_emoji_id"].as_str()?;
            valid_id(id).then(|| {
                (
                    e["offset"].as_u64().unwrap_or(0) as usize,
                    e["length"].as_u64().unwrap_or(0) as usize,
                    id.to_string(),
                )
            })
        })
        .collect();
    if ce.is_empty() {
        return text.to_string();
    }
    ce.sort();
    let u: Vec<u16> = text.encode_utf16().collect();
    let mut out = String::new();
    let mut at = 0;
    for (off, len, id) in ce {
        if off < at || off + len > u.len() {
            continue;
        }
        out.push_str(&String::from_utf16_lossy(&u[at..off]));
        out.push_str(&format!(
            "<tg-emoji emoji-id=\"{}\">{}</tg-emoji>",
            id,
            String::from_utf16_lossy(&u[off..off + len])
        ));
        at = off + len;
    }
    out.push_str(&String::from_utf16_lossy(&u[at..]));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 3.85: icons written from many threads at once are all kept (the read-change-write is one at a time)
    #[test]
    fn icons_saved_together_are_all_kept() {
        let dir = std::env::temp_dir().join(format!("kanki-icons-{}", crate::util::rand_token(8)));
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let db = std::sync::Arc::new(Db::open(&dir.join("t.db").to_string_lossy()));
        let hs: Vec<_> = (0..16)
            .map(|i| {
                let db = db.clone();
                std::thread::spawn(move || {
                    set_icon(
                        &db,
                        &format!("k{}", i),
                        Some(&format!("5368324170671{:06}", i)),
                    )
                })
            })
            .collect();
        for h in hs {
            assert!(h.join().is_ok());
        }
        let m = icons(&db);
        assert_eq!(m.len(), 16);
        assert_eq!(m.get("k3").map(String::as_str), Some("5368324170671000003"));
        set_icon(&db, "k3", None);
        assert_eq!(icons(&db).len(), 15);
        drop(db);
        assert!(std::fs::remove_dir_all(&dir).is_ok());
    }

    #[test]
    fn a_premium_emoji_takes_the_place_of_the_plain_one() {
        assert_eq!(without_lead_emoji("🛒 خرید اشتراک"), "خرید اشتراک");
        assert_eq!(without_lead_emoji("⬅️ بازگشت"), "بازگشت");
        // a text without a leading emoji stays as it is
        assert_eq!(without_lead_emoji("خرید اشتراک"), "خرید اشتراک");
        assert_eq!(without_lead_emoji("Kanki 🚀"), "Kanki 🚀");
        assert_eq!(without_lead_emoji("🛒"), "🛒");
    }

    #[test]
    fn premium_emoji_in_a_text_are_kept() {
        // "سلام 🔥 خوش آمدی": 🔥 is two UTF-16 units at offset 5
        let m = json!({"entities": [{"type": "custom_emoji", "offset": 5, "length": 2, "custom_emoji_id": "5368324170671202286"}]});
        assert_eq!(
            keep_custom_emoji("سلام 🔥 خوش آمدی", &m),
            "سلام <tg-emoji emoji-id=\"5368324170671202286\">🔥</tg-emoji> خوش آمدی"
        );
        // no custom emoji: the same text
        assert_eq!(keep_custom_emoji("سلام", &json!({})), "سلام");
        // a bad id or a place outside the text is left out
        let bad = json!({"entities": [{"type": "custom_emoji", "offset": 50, "length": 2, "custom_emoji_id": "5368324170671202286"}, {"type": "custom_emoji", "offset": 0, "length": 2, "custom_emoji_id": "x"}]});
        assert_eq!(keep_custom_emoji("🔥 hi", &bad), "🔥 hi");
        assert_eq!(first_custom(&m), Some(("5368324170671202286".into(), 5, 2)));
    }

    #[test]
    fn colours_are_shared_where_the_bot_shares_them() {
        assert_eq!(style_key("buy"), Some("buy"));
        assert_eq!(style_key("pay_ton"), Some("pay"));
        assert_eq!(style_key("cfg_w"), Some("cfg"));
        assert_eq!(style_key("back"), Some("back"));
        assert_eq!(style_key("home"), None);
        assert!(valid_id("5368324170671202286") && !valid_id("12a") && !valid_id(""));
    }
}
