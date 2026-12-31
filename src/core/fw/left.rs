//! What was asked for while the state could not be locked (`file_lock`), done later: nobody asks a second time for a port
//! that was opened or closed once (a certificate, a deleted service, a button of the admin).
use super::*;
use std::sync::MutexGuard;

#[derive(Default, Debug, PartialEq)]
pub(super) struct Left {
    /// owner -> the rules it wants now (`sync`; the newest counts)
    pub(super) owners: BTreeMap<String, BTreeSet<String>>,
    /// the unused rules the admin wants closed (`close_unused` looks again whether they are)
    pub(super) close: BTreeSet<String>,
    /// the guard's switch was pressed anew (`guard_reset_note`)
    pub(super) guard_anew: bool,
}

#[cfg(not(test))]
pub(super) fn left() -> MutexGuard<'static, Left> {
    static L: Mutex<Left> = Mutex::new(Left {
        owners: BTreeMap::new(),
        close: BTreeSet::new(),
        guard_anew: false,
    });
    L.lock().unwrap_or_else(|e| e.into_inner())
}

// Tests: each test thread has its own, like its state
#[cfg(test)]
pub(super) fn left() -> MutexGuard<'static, Left> {
    thread_local! {
        static L: &'static Mutex<Left> = Box::leak(Box::default());
    }
    L.with(|l| l.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Does once more what was left; what still cannot be done is left again
pub(super) fn again() {
    let owners: Vec<String> = left().owners.keys().cloned().collect();
    for owner in owners {
        // (taken out with the lock held: what the owner asks for meanwhile is newer and comes after)
        let mut seen = lock().lock().unwrap_or_else(|e| e.into_inner());
        let want = left().owners.remove(&owner);
        if let Some(want) = want {
            sync_held(&mut seen, &owner, want);
        }
    }
    let close = std::mem::take(&mut left().close);
    if !close.is_empty() {
        close_unused(&close.into_iter().collect::<Vec<_>>());
    }
    let guard_anew = std::mem::take(&mut left().guard_anew);
    if guard_anew {
        guard_reset_note();
    }
}

/// Every `AGAIN_SECS`, for as long as the program runs (a thread: ufw blocks)
pub fn again_loop() {
    std::thread::spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_secs(AGAIN_SECS));
        again();
    });
}
