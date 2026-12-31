//! Turning it on so that nobody is locked out: it goes back by itself unless it is confirmed
use super::*;

/// The firewall guard of this server
#[derive(Serialize, Deserialize, Default, Debug, PartialEq, Clone)]
#[serde(default)]
pub struct Guard {
    /// ufw is on with only Kanki's ports and SSH open
    pub on: bool,
    /// Kanki turned ufw on (it was off): turning the guard off turns ufw off again
    pub by_kanki: bool,
    /// when it was turned on (unix seconds)
    pub since: i64,
    /// the panel saw the server still working afterwards
    pub confirmed: bool,
    /// why it is off although the panel asked for it ("" = nothing to say)
    pub note: String,
}

/// without the panel's confirmation this long after turning ufw on, the server turns it off again
pub const GUARD_CONFIRM_SECS: i64 = 180;

/// Turn ufw on with only `want` (and SSH) open. SSH must be in ufw before it is turned on. Returns whether
/// Kanki turned ufw on, the default policies from before, and the rules it added; a failure half way is undone. Blocking.
pub(super) fn enable(want: &BTreeSet<String>) -> Result<(bool, Policies, Vec<String>), String> {
    if !install_ufw() {
        return Err("ufw is not installed and could not be installed".into());
    }
    // what a roll back restores: without it the guard is not turned on
    let prior = read_policies()?;
    let was = ufw_active()?;
    let have = added_rules();
    let mut added = vec![];
    for r in want.iter().filter(|r| !have.contains(*r)) {
        if ufw_allow(r) {
            added.push(r.clone());
        }
    }
    let have = added_rules();
    let ssh: Vec<String> = ssh_ports().into_iter().map(|p| rule(p, false)).collect();
    if let Some(r) = ssh.iter().find(|r| !have.contains(*r)) {
        return Err(format!(
            "SSH ({}) could not be allowed in ufw: not turned on",
            r
        ));
    }
    let turn_on = || -> Result<(), String> {
        // forwarding stays open: VPN users and tunnels pass through this server as before
        for (policy, dir) in [
            ("allow", "outgoing"),
            ("allow", "routed"),
            ("deny", "incoming"),
        ] {
            let (ok, out) = ufw(&["default", policy, dir]);
            if !ok {
                return Err(format!(
                    "\"ufw default {} {}\" failed: {}",
                    policy,
                    dir,
                    crate::sys::last_line(&out)
                ));
            }
        }
        if !was {
            let (ok, out) = ufw(&["--force", "enable"]);
            if !ok {
                return Err(format!(
                    "ufw could not be turned on: {}",
                    crate::sys::last_line(&out)
                ));
            }
            // ufw keeps its rules in its own chains; ours (VPN NAT and forwarding) stay as they were
            ufw_logged(&["reload"]);
        }
        if !ufw_active()? {
            return Err("ufw did not turn on".into());
        }
        Ok(())
    };
    if let Err(e) = turn_on() {
        // a policy already changed (or ufw half on) must not stay: the server is left as it was
        return Err(match undo(!was, Some(&prior)) {
            Ok(()) => e,
            Err(u) => format!("{}; undoing it failed too: {}", e, u),
        });
    }
    Ok((!was, prior, added))
}

/// One round of the guard (every report of the agent, and the panel's own loop): `want` is what the
/// panel asks (None = a panel that knows nothing of it), `confirm` that the panel saw this server still
/// working. Returns the guard's state. Blocking.
pub fn guard_tick(want: Option<bool>, confirm: bool) -> Guard {
    // installing ufw can take minutes: not while holding what the other Kanki programs here wait on. 3.85: only
    // when the guard is really about to be turned on (not after a failure or a roll back the panel did not
    // ask anew for: apt ran on every report then)
    if want == Some(true) && !ufw_here() {
        let about_to = {
            let file = file_lock();
            file.as_ref()
                .and_then(|_| load_checked())
                .is_some_and(|s| !s.guard.on && s.guard.note.is_empty())
        };
        if about_to {
            install_ufw();
        }
    }
    let mut seen = lock().lock().unwrap_or_else(|e| e.into_inner());
    // (asked again on every round: nothing is left to do for later)
    let Some(_file) = file_lock() else {
        return Guard {
            note: "the firewall state cannot be locked".into(),
            ..Default::default()
        };
    };
    let Some(mut st) = load_checked() else {
        return Guard {
            note: "the firewall state is broken".into(),
            ..Default::default()
        };
    };
    let now = crate::util::now();
    let before = st.guard.clone();
    let prior_before = st.prior.clone();
    let mut opened = false;
    match want {
        Some(true) if !st.guard.on => {
            // asked again after it was rolled back or turned off by hand: only when the panel asks anew. Not while the ports of
            // the tunnels here are unknown: it would cut them (tried again on the next round)
            let tunnels = if st.guard.note.is_empty() {
                tunnel_wants()
            } else {
                None
            };
            // (the tunnel's lock is held until ufw is on: its agent wants no other port meanwhile)
            if let Some((tunnels, _tlock)) = tunnels {
                forget_ssh_ports();
                let need = needed_with(&st, &tunnels);
                match enable(&need) {
                    Ok((by, prior, added)) => {
                        st.opened.extend(added);
                        st.guard = Guard {
                            on: true,
                            by_kanki: by,
                            since: now,
                            confirmed: false,
                            note: String::new(),
                        };
                        st.prior = Some(prior);
                        // every owner's rules are in ufw now: no early return in `sync` keeps one out
                        seen.clear();
                        eprintln!("firewall: on, {} rule(s) open, the rest closed; waiting for the panel to confirm", need.len());
                    }
                    Err(e) => {
                        eprintln!("firewall: {}", e);
                        st.guard.note = e;
                    }
                }
            }
        }
        // on, and asked for still or not asked at all: the agent ticks with `None` while it cannot reach the
        // panel, so the deadline below runs on this server's own clock whether the panel answers or not
        Some(true) | None if st.guard.on => {
            // ufw that does not answer for a moment is still on: taken for off, the server would open to all, and what the
            // panel confirms or never confirmed would be passed over
            let off = ufw_active().map_or_else(
                |e| {
                    eprintln!("firewall: taken as still on: {}", e);
                    false
                },
                |on| !on,
            );
            if off {
                // turned off by hand on the server: not turned on again behind the admin's back; the default
                // policies are put back as they were before the guard (ufw keeps them for its next start)
                if let Err(e) = undo(false, st.prior.as_ref()) {
                    eprintln!("firewall: ufw was turned off by hand; its default policies could not be put back: {}", e);
                }
                st.guard = Guard {
                    note: "ufw was turned off on the server".into(),
                    ..Default::default()
                };
                st.prior = None;
            } else if !st.guard.confirmed && confirm {
                st.guard.confirmed = true;
                eprintln!("firewall: confirmed by the panel");
            } else if !st.guard.confirmed && now - st.guard.since > GUARD_CONFIRM_SECS {
                match undo(st.guard.by_kanki, st.prior.as_ref()) {
                    Ok(()) => {
                        eprintln!(
                            "firewall: the panel did not confirm within {} s: rolled back",
                            GUARD_CONFIRM_SECS
                        );
                        st.guard = Guard { note: "rolled back: the panel did not see this server working with the firewall on".into(), ..Default::default() };
                        st.prior = None;
                    }
                    // still on and unconfirmed: the next round tries again
                    Err(e) => eprintln!(
                        "firewall: the roll back failed, tried again on the next round: {}",
                        e
                    ),
                }
            } else if want == Some(true) {
                // something new listens or was added since: open it too (the tunnels' ports on the next round when their
                // agent is at work on them now)
                let (tunnels, _tlock) = tunnel_wants().unwrap_or_default();
                let have = added_rules();
                let need = needed_with(&st, &tunnels);
                for r in need.into_iter().filter(|r| !have.contains(r)) {
                    if ufw_allow(&r) {
                        // Kanki's own from now on: closed by itself when what needed it is gone
                        st.opened.insert(r);
                        opened = true;
                    }
                }
            }
        }
        Some(true) | None => {}
        Some(false) => {
            if st.guard.on {
                match undo(st.guard.by_kanki, st.prior.as_ref()) {
                    Ok(()) => {
                        eprintln!("firewall: off (as before the guard)");
                        st.guard = Guard::default();
                        st.prior = None;
                    }
                    // stays on: the panel asks again on its next answer
                    Err(e) => eprintln!("firewall: the guard could not be turned off, tried again on the next round: {}", e),
                }
            } else {
                st.guard = Guard::default();
            }
        }
    }
    if opened || st.guard != before || st.prior != prior_before {
        save(&st);
        *report_cache().lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    st.guard
}

/// The panel asked for the guard anew (a press of the switch): a note of an earlier failure is forgotten
pub fn guard_reset_note() {
    let Some(_file) = file_lock() else {
        left().guard_anew = true;
        return;
    };
    if let Some(mut st) = load_checked() {
        if !st.guard.note.is_empty() {
            st.guard.note.clear();
            save(&st);
        }
    }
}
