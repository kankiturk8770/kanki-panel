//! The panel's copy of what the controller says. Readings are numbered as they begin: the loop reads every few seconds
//! and every change of an admin reads again, so an older answer may come in last. It never takes the place of a newer
//! one (a tunnel just made was gone from the page and the subscription again until the next round).
use super::{Agent, Route, Tunnel};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
#[cfg(not(test))]
use std::sync::RwLock;

/// What the panel last heard from the controller
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub tunnels: Vec<Tunnel>,
    pub agents: Vec<Agent>,
    pub routes: Vec<Route>,
    /// when it was taken (0 = never)
    pub at: i64,
    /// why the last refresh failed ("" = it worked)
    pub error: String,
    /// the number of the reading the lists are from (`put` gives it)
    pub(super) seq: u64,
}

/// The number of a reading that begins now
pub(super) fn begin() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// Puts in what reading `seq` found, unless a later one is in already. Gives the copy it replaced
pub(super) fn put(seq: u64, found: Snapshot) -> Option<Arc<Snapshot>> {
    with(|s| (seq > s.seq).then(|| std::mem::replace(s, Arc::new(Snapshot { seq, ..found }))))
}

/// Reading `seq` failed: the last good copy stays (a controller restart must not empty the subscription's tunnel
/// copies) and says why, unless a later reading is in already
pub(super) fn failed(seq: u64, why: &str) {
    with(|s| {
        if seq > s.seq {
            Arc::make_mut(s).error = why.to_string();
        }
    })
}

#[cfg(not(test))]
fn cell() -> &'static RwLock<Arc<Snapshot>> {
    static S: std::sync::OnceLock<RwLock<Arc<Snapshot>>> = std::sync::OnceLock::new();
    S.get_or_init(|| RwLock::new(Arc::new(Snapshot::default())))
}

#[cfg(not(test))]
fn with<T>(f: impl FnOnce(&mut Arc<Snapshot>) -> T) -> T {
    f(&mut cell().write().unwrap_or_else(|e| e.into_inner()))
}

/// The panel's copy of the controller's state
#[cfg(not(test))]
pub fn snapshot() -> Arc<Snapshot> {
    cell().read().unwrap_or_else(|e| e.into_inner()).clone()
}

// Tests: each test thread has its own copy (the controller is the boundary that is faked), so tests that set one
// never see another's
#[cfg(test)]
thread_local! {
    static TEST_SNAP: std::cell::RefCell<Arc<Snapshot>> = std::cell::RefCell::new(Arc::new(Snapshot::default()));
}

#[cfg(test)]
fn with<T>(f: impl FnOnce(&mut Arc<Snapshot>) -> T) -> T {
    TEST_SNAP.with(|s| f(&mut s.borrow_mut()))
}

#[cfg(test)]
pub fn snapshot() -> Arc<Snapshot> {
    TEST_SNAP.with(|s| s.borrow().clone())
}

/// Tests: `f` for another thread, which then sees the controller's state as this one does
#[cfg(test)]
pub fn test_carried<T>(f: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let seen = snapshot();
    move || {
        with(|s| *s = seen);
        f()
    }
}

/// Tests: the agents the controller has, by the panel's server ids
#[cfg(test)]
pub fn test_set_agents(ids: &[&str]) {
    let agents = ids
        .iter()
        .map(|id| Agent {
            id: super::agent_id(id),
            ..Default::default()
        })
        .collect();
    put(
        begin(),
        Snapshot {
            agents,
            at: 1,
            ..Default::default()
        },
    );
}

/// Tests: the live state of the tunnels as this test thread sees it
#[cfg(test)]
pub fn test_set_routes(routes: Vec<super::Route>) {
    put(
        begin(),
        Snapshot {
            routes,
            at: 1,
            ..Default::default()
        },
    );
}

/// Tests: the controller's state as this test thread sees it
#[cfg(test)]
pub fn test_set(tunnels: Vec<Tunnel>) {
    put(
        begin(),
        Snapshot {
            tunnels,
            at: 1,
            ..Default::default()
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(names: &[&str]) -> Snapshot {
        let tunnel = |n: &&str| Tunnel {
            id: n.to_string(),
            ..Default::default()
        };
        Snapshot {
            tunnels: names.iter().map(tunnel).collect(),
            at: 1,
            ..Default::default()
        }
    }

    fn ids() -> Vec<String> {
        snapshot().tunnels.iter().map(|t| t.id.clone()).collect()
    }

    /// The loop asked before a tunnel was made, the admin's change asked after it, and the loop's answer came last
    #[test]
    fn an_older_answer_never_replaces_a_newer_one() {
        let (before, after) = (begin(), begin());
        assert!(put(after, found(&["old", "new"])).is_some());
        assert!(put(before, found(&["old"])).is_none());
        assert_eq!(ids(), ["old", "new"]);
        // nor does its failure say anything about the copy that is in
        failed(before, "broke off");
        assert_eq!(snapshot().error, "");
        let was = put(begin(), found(&["old"])).expect("the newest reading goes in");
        assert_eq!((was.tunnels.len(), ids()), (2, vec!["old".to_string()]));
    }

    /// A reading that failed keeps the last good lists, and a good one still under way may take their place
    #[test]
    fn a_failed_reading_keeps_the_last_good_copy() {
        put(begin(), found(&["a"]));
        let slow = begin();
        failed(begin(), "not reachable");
        assert_eq!(
            (ids(), snapshot().error.as_str()),
            (vec!["a".to_string()], "not reachable")
        );
        assert!(put(slow, found(&["a", "b"])).is_some());
        assert_eq!((ids().len(), snapshot().error.as_str()), (2, ""));
    }
}
