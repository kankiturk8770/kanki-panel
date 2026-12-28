//! Traffic counted by a program that never resets its counters (Xray, Hysteria2): what a report adds to what was already
//! counted. A report that is lost or sent twice changes nothing, and a restart of the program loses nothing: its last
//! counters come along once more with the first ones of the next process.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The running totals of one process, by user (or inbound). The same thing is the cursor: what was counted last.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Counted {
    /// the process they belong to
    pub run: String,
    pub users: BTreeMap<String, i64>,
}

impl Counted {
    /// What every counter moved since `prev` (another process's counters started at 0)
    fn since(&self, prev: &Counted) -> Vec<(String, i64)> {
        self.users
            .iter()
            .filter_map(|(k, n)| {
                let was = prev.users.get(k).filter(|_| prev.run == self.run);
                let n = (*n).max(0);
                // (a counter that went back is broken: what it shows is taken as new)
                let d = was.map_or(n, |w| if n >= *w { n - w } else { n });
                (d > 0).then(|| (k.clone(), d))
            })
            .collect()
    }
}

/// The cursor kept in setting `key`, for what a report adds to it. None = it is there and cannot be read: how much of
/// `now` was counted before is not known, so nothing of it counts and the cursor starts again at `now`
pub fn cursor(app: &crate::App, key: &str) -> Option<Counted> {
    match app.db.read_json(key) {
        Ok(c) => Some(c.unwrap_or_default()),
        Err(e) => {
            eprintln!("traffic: counted from here on again: {}", e);
            None
        }
    }
}

/// What moved since the cursor `prev`: the rest of the process `before` this one, when the cursor still stands in it, and
/// what this one counted
pub fn moved(prev: &Counted, before: Option<&Counted>, now: &Counted) -> Vec<(String, i64)> {
    let mut v = match before {
        Some(b) if !b.run.is_empty() && b.run == prev.run && b.run != now.run => b.since(prev),
        _ => vec![],
    };
    v.extend(now.since(prev));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(run: &str, users: &[(&str, i64)]) -> Counted {
        Counted {
            run: run.into(),
            users: users.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        }
    }

    #[test]
    fn nothing_is_lost_and_nothing_counts_twice() {
        let sum = |v: Vec<(String, i64)>| v.iter().map(|x| x.1).sum::<i64>();
        let a = c("p1", &[("ali", 100), ("sara", 5)]);
        assert_eq!(sum(moved(&Counted::default(), None, &a)), 105);
        // the same report again, and one after a lost one
        assert!(moved(&a, None, &a).is_empty());
        assert_eq!(sum(moved(&a, None, &c("p1", &[("ali", 170)]))), 70);
        // the program restarted: what it counted last before that, and what the new process has
        let last = c("p1", &[("ali", 130), ("sara", 5)]);
        let new = c("p2", &[("ali", 7)]);
        assert_eq!(sum(moved(&a, Some(&last), &new)), 37);
        assert_eq!(sum(moved(&new, Some(&last), &new)), 0);
        // a process the panel never heard of is not «the one before»
        assert_eq!(sum(moved(&new, Some(&c("p0", &[("ali", 9_000)])), &new)), 0);
        // negative and falling counters never take anything back
        assert_eq!(
            sum(moved(&a, None, &c("p1", &[("ali", -5), ("sara", 2)]))),
            2
        );
    }
}
