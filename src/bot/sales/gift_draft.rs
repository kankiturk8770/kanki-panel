//! A gift or a code while the owner puts it together: what it is, who gets it, and how what they type is read
use super::*;

/// The most one gift adds to an account
pub(super) const MAX_GB: f64 = 1000.0;
pub(super) const MAX_DAYS: i64 = 365;
pub(super) const MAX_NOTE: usize = 500;
/// The longest text of the channel post's button (a phone cuts a longer one)
pub(super) const MAX_BUTTON: usize = 40;
/// An account is due for renewal this long before its end, and this long after it
const DUE_BEFORE: i64 = 5 * 86_400;
const DUE_AFTER: i64 = 30 * 86_400;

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
    /// a percent that is not on a button
    Pct,
    /// the text of the channel post's button
    Button,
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
    /// the text of the channel post's button ("" = what the code gives)
    pub(super) button: String,
}

impl Draft {
    pub(super) fn gift(to: To) -> Self {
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
            button: String::new(),
        }
    }

    pub(super) fn code() -> Self {
        Draft {
            code: format!("OFF{}", crate::util::rand_digits(5)),
            ..Draft::gift(To::Nobody)
        }
    }

    /// A code for the Kanki app, posted in the channel with its button
    pub(super) fn post() -> Self {
        Draft {
            to: To::Channel,
            tiers: vec!["vip"],
            ..Draft::code()
        }
    }

    pub(super) fn is_gift(&self) -> bool {
        self.code.is_empty()
    }
}

/// `text` as the days and gigabytes of a gift: «5» or «5 2» = GB and days
pub(super) fn read_amount(text: &str) -> Option<(f64, i64)> {
    let mut it = text.split_whitespace();
    let gb: f64 = bounded(it.next()?, 0.0, MAX_GB)?;
    let days = match it.next() {
        Some(x) => x.parse().ok().filter(|d| (0..=MAX_DAYS).contains(d))?,
        None => 0,
    };
    (it.next().is_none() && (gb > 0.0 || days > 0)).then_some(((gb * 2.0).round() / 2.0, days))
}

/// A code as an admin types it: `[A-Z0-9_-]`, 3 to 24
pub(super) fn read_code(text: &str) -> Option<String> {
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
pub(super) fn due(u: &User, t: i64) -> bool {
    let end = u.expires_at > 0 && (t - DUE_AFTER..t + DUE_BEFORE).contains(&u.expires_at);
    let full = u.limit_gb > 0.0 && u.used_gb() >= u.limit_gb * 0.85;
    end || (full && !u.expired())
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
