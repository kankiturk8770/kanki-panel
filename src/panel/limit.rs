//! Request limits per IP, against spam and guessing: the login, and the public subscription paths.
//! Counted in memory in fixed windows; a restart starts them again.
use crate::util::now;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

type Table = Mutex<HashMap<String, (u32, i64)>>;

fn table(name: &'static str) -> &'static Table {
    static T: OnceLock<Mutex<HashMap<&'static str, &'static Table>>> = OnceLock::new();
    let mut m = T
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    m.entry(name).or_insert_with(|| Box::leak(Box::default()))
}

/// Counts one request of `key`; false when it is past `max` in the last `window` seconds
pub fn hit(name: &'static str, key: &str, max: u32, window: i64) -> bool {
    let key = crate::util::limit_key(key);
    let mut m = table(name).lock().unwrap_or_else(|e| e.into_inner());
    let t = now();
    // old entries go, so many addresses cannot grow the table without limit
    trim(&mut m, 20000, max.saturating_add(1), window, t);
    let e = m.entry(key).or_insert((0, t));
    if t - e.1 >= window {
        *e = (0, t);
    }
    e.0 = e.0.saturating_add(1);
    e.0 <= max
}

/// Keeps a table of (count, window start) per address below `cap`: entries older than `window` go, then the oldest
/// ones that are not locked (a count of `locked` or more) until half of `cap` is left, so the next full scan is `cap
/// / 2` new addresses away (not one on every request). A locked address is kept: many new addresses cannot buy its
/// way out of its lock; only when locked ones alone pass `cap` do the oldest of them go. Exactly as many go as must
/// (never the whole table because their window starts are equal).
pub fn trim(m: &mut HashMap<String, (u32, i64)>, cap: usize, locked: u32, window: i64, t: i64) {
    if m.len() <= cap {
        return;
    }
    m.retain(|_, e| t - e.1 < window);
    let target = cap / 2;
    if m.len() <= target {
        return;
    }
    // unlocked first, each kind oldest first
    let mut order: Vec<(bool, i64, String)> = m
        .iter()
        .map(|(k, e)| (e.0 >= locked, e.1, k.clone()))
        .collect();
    order.sort_unstable();
    let excess = m.len() - target;
    for (is_locked, _, k) in order.into_iter().take(excess) {
        if is_locked && m.len() <= cap {
            break;
        }
        m.remove(&k);
    }
}

/// Whether `key` is already past `max` (without counting this request)
pub fn over(name: &'static str, key: &str, max: u32, window: i64) -> bool {
    let m = table(name).lock().unwrap_or_else(|e| e.into_inner());
    matches!(m.get(&crate::util::limit_key(key)), Some((n, t)) if *n >= max && now() - *t < window)
}

/// Login: at most 20 tries a minute from one address (5 wrong passwords also lock it for an hour, auth.rs)
pub const LOGIN: (u32, i64) = (20, 60);
/// Subscription and config paths: 1200 requests a minute per address. Iranian mobile networks put many
/// phones behind one address, and a Kanki app asks every subscription host at once for the page and each
/// config (a refresh of one user with 20 configs is ~60 requests), so 240 locked whole neighbourhoods out.
pub const SUB: (u32, i64) = (1200, 60);
/// Unknown subscription codes: after 200 in an hour the address waits (bots guessing codes; a code has a
/// long random part, so guessing needs millions). An old link after "new link" is also unknown, and its
/// apps keep asking every few hours on every host: 40 blocked everyone behind the same address.
pub const SUB_MISS: (u32, i64) = (200, 3600);

/// The paths anyone can open without signing in that give a user's data
pub fn is_sub_path(path: &str) -> bool {
    path.starts_with("/sub/") || path.starts_with("/api/config/")
}

/// The other public paths (3.68): (table, max, window seconds) per address. An app download is 5 a minute;
/// the installer's files, a move and a join a few; the tunnel agents report often (several servers may share
/// one address behind NAT).
pub fn public_path_limit(path: &str) -> Option<(&'static str, u32, i64)> {
    // 3.77: the Kanki app's API: a trial claim 5 an hour, an order or a toman handover 20 in 10 minutes, a status
    // read 120 a minute (an app polls while it waits), the catalog and the return link a few a minute
    if path == "/api/app/trial" {
        return Some(("app_trial", 5, 3600));
    }
    if path.starts_with("/api/app/orders/") {
        return Some(("app_status", 120, 60));
    }
    if path.starts_with("/api/app/toman-intent/") {
        return Some(("app_status", 120, 60));
    }
    if path == "/api/app/orders" || path == "/api/app/toman-intent" {
        return Some(("app_order", 20, 600));
    }
    if path.starts_with("/api/app/") {
        return Some(("app_api", 60, 60));
    }
    if path.starts_with("/sub/") && path.contains("/app/") {
        return Some(("sub_app", 5, 60));
    }
    if path.starts_with("/dl/") {
        return Some(("dl", 20, 60));
    }
    if path.starts_with("/move/") {
        return Some(("move", 30, 60));
    }
    if path.starts_with("/join/") {
        return Some(("join", 10, 60));
    }
    if path.starts_with("/tunnel/") {
        return Some(("tunnel", 600, 60));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_public_path_has_its_limit() {
        assert_eq!(
            public_path_limit("/sub/kanki-1-x/app/arm64-v8a").map(|x| x.1),
            Some(5)
        );
        assert_eq!(
            public_path_limit("/join/register").map(|x| x.0),
            Some("join")
        );
        assert_eq!(
            public_path_limit("/dl/kanki-panel").map(|x| x.0),
            Some("dl")
        );
        assert!(
            public_path_limit("/sub/kanki-1-x").is_none()
                && public_path_limit("/api/users").is_none()
        );
        assert_eq!(
            public_path_limit("/api/app/trial"),
            Some(("app_trial", 5, 3600))
        );
        assert_eq!(
            public_path_limit("/api/app/orders/abc/status").map(|x| x.0),
            Some("app_status")
        );
        assert_eq!(
            public_path_limit("/api/app/toman-intent").map(|x| x.0),
            Some("app_order")
        );
        for _ in 0..5 {
            assert!(hit("sub_app", "198.51.100.9", 5, 60));
        }
        assert!(!hit("sub_app", "198.51.100.9", 5, 60));
    }

    #[test]
    fn stops_after_the_limit() {
        for _ in 0..3 {
            assert!(hit("test", "1.2.3.4", 3, 60));
        }
        assert!(!hit("test", "1.2.3.4", 3, 60));
        assert!(over("test", "1.2.3.4", 3, 60));
        // another address is not affected
        assert!(hit("test", "5.6.7.8", 3, 60) && !over("test", "5.6.7.8", 3, 60));
    }

    #[test]
    fn a_full_table_drops_its_older_half() {
        let mut m: HashMap<String, (u32, i64)> = (0..101)
            .map(|i| (format!("ip{}", i), (1, 1000 + i)))
            .collect();
        // all still inside the window: the older entries go, the newest stay
        trim(&mut m, 100, 5, 3600, 1200);
        assert_eq!(m.len(), 50);
        assert!(m.contains_key("ip100") && !m.contains_key("ip0"));
        // below the cap nothing is touched
        let n = m.len();
        trim(&mut m, 100, 5, 1, 99999);
        assert_eq!(m.len(), n);
    }

    /// 3.85: equal window starts never empty the table, and a locked address survives a flood of new ones
    #[test]
    fn a_flood_neither_wipes_the_table_nor_frees_a_lock() {
        let mut m: HashMap<String, (u32, i64)> =
            (0..101).map(|i| (format!("ip{}", i), (1, 1000))).collect();
        m.insert("bad".into(), (9, 900));
        trim(&mut m, 100, 5, 3600, 1200);
        assert_eq!(m.len(), 50);
        assert_eq!(
            m.get("bad"),
            Some(&(9, 900)),
            "the oldest entry, but locked"
        );
        // locked ones alone past the cap: the oldest of them go, down to the cap
        let mut m: HashMap<String, (u32, i64)> = (0..150)
            .map(|i| (format!("l{}", i), (9, 1000 + i)))
            .collect();
        trim(&mut m, 100, 5, 3600, 1200);
        assert_eq!(m.len(), 100);
        assert!(m.contains_key("l149") && !m.contains_key("l0"));
        // the counter never wraps around to «allowed»
        let mut n = u32::MAX - 1;
        for _ in 0..3 {
            n = n.saturating_add(1);
        }
        assert_eq!(n, u32::MAX);
    }
}

#[cfg(test)]
mod v6_tests {
    /// 3.85.2: one IPv6 customer holds a whole /64: every address in it shares one count, another /64 has its own,
    /// IPv4 and IPv4-mapped IPv6 count as the same IPv4 address
    #[test]
    fn a_v6_prefix_is_one_address_for_the_limits() {
        assert_eq!(
            crate::util::limit_key("2001:db8:1:2:aaaa::1"),
            "2001:db8:1:2::/64"
        );
        assert_eq!(crate::util::limit_key("::ffff:1.2.3.4"), "1.2.3.4");
        assert_eq!(crate::util::limit_key("1.2.3.4"), "1.2.3.4");
        assert_eq!(crate::util::limit_key("not-an-ip"), "not-an-ip");
        let n = "v6test";
        for i in 0..3u16 {
            assert!(
                super::hit(n, &format!("2001:db8:1:2::{:x}", i + 1), 3, 60),
                "{}",
                i
            );
        }
        // the fourth from the same /64, from another address in it: refused
        assert!(!super::hit(n, "2001:db8:1:2:ffff:ffff:ffff:ffff", 3, 60));
        assert!(super::over(n, "2001:db8:1:2::99", 3, 60));
        // the next /64 is someone else
        assert!(super::hit(n, "2001:db8:1:3::1", 3, 60));
        assert!(!super::over(n, "2001:db8:1:3::1", 3, 60));
    }
}
