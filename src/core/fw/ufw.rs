//! ufw itself: its rules read, one added, one taken away
use super::*;

/// ufw's default policies ("allow", "deny" or "reject") as `ufw default` takes them
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub(super) struct Policies {
    pub(super) incoming: String,
    pub(super) outgoing: String,
    pub(super) routed: String,
}

pub(super) const UFW_DEFAULTS: &str = "/etc/default/ufw";

/// The default policies written in /etc/default/ufw (ufw keeps them there, on or off)
pub(super) fn policies_of(text: &str) -> Result<Policies, String> {
    let get = |key: &str| -> Result<String, String> {
        let v = text
            .lines()
            .filter_map(|l| {
                l.split('#')
                    .next()?
                    .trim()
                    .strip_prefix(key)?
                    .trim_start()
                    .strip_prefix('=')
            })
            .next_back()
            .map(|v| v.trim().trim_matches('"').trim().to_ascii_uppercase())
            .ok_or_else(|| format!("{} is not set in {}", key, UFW_DEFAULTS))?;
        match v.as_str() {
            "ACCEPT" => Ok("allow".into()),
            "DROP" => Ok("deny".into()),
            "REJECT" => Ok("reject".into()),
            _ => Err(format!("{}={} in {} is not a policy", key, v, UFW_DEFAULTS)),
        }
    };
    Ok(Policies {
        incoming: get("DEFAULT_INPUT_POLICY")?,
        outgoing: get("DEFAULT_OUTPUT_POLICY")?,
        routed: get("DEFAULT_FORWARD_POLICY")?,
    })
}

pub(super) fn read_policies() -> Result<Policies, String> {
    let text = std::fs::read_to_string(UFW_DEFAULTS)
        .map_err(|e| format!("{} cannot be read: {}", UFW_DEFAULTS, e))?;
    policies_of(&text)
}

/// Undo the guard: ufw off again when Kanki turned it on, and the default policies as they were before
/// (incoming first: what was reachable before is reachable again before anything else is touched)
pub(super) fn undo(by_kanki: bool, prior: Option<&Policies>) -> Result<(), String> {
    if by_kanki {
        let (ok, out) = ufw(&["--force", "disable"]);
        if !ok {
            return Err(format!(
                "ufw could not be turned off: {}",
                crate::sys::last_line(&out)
            ));
        }
    }
    let Some(p) = prior else {
        // a guard turned on before 3.85.3 did not keep them: ufw is off when Kanki turned it on, otherwise the
        // admin's own ufw stays as it is
        return Ok(());
    };
    for (dir, policy) in [
        ("incoming", &p.incoming),
        ("outgoing", &p.outgoing),
        ("routed", &p.routed),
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
    Ok(())
}

/// rule numbers in `ufw status numbered` for exactly `r` (v4 and v6), highest first (deleting one renumbers
/// the ones after it)
pub(super) fn numbered(status: &str, r: &str) -> Vec<u32> {
    let mut v: Vec<u32> = status
        .lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let rest = l.strip_prefix('[')?;
            let (n, tail) = rest.split_once(']')?;
            let f: Vec<&str> = tail.split_whitespace().filter(|x| *x != "(v6)").collect();
            // 3.85: only an allow from anywhere ("[ 2] 53/udp ALLOW IN Anywhere"), never one limited to a source
            (f.first() == Some(&r)
                && f.get(1) == Some(&"ALLOW")
                && f.get(2) == Some(&"IN")
                && f.get(3) == Some(&"Anywhere"))
            .then(|| n.trim().parse().ok())
            .flatten()
        })
        .collect();
    v.sort_unstable_by(|a, b| b.cmp(a));
    v.dedup();
    v
}

/// Deletes the allow rule `r` and says whether ufw really no longer has it (an error: ufw does not say). `ufw delete
/// allow X` exits 0 even for a rule it does not find (one added as `proto udp to any port X`, with a comment, …): then the
/// rule is deleted by its numbers.
pub(super) fn ufw_delete(r: &str) -> Result<bool, String> {
    if !valid_rule(r) {
        return Ok(false);
    }
    // its exit status says nothing (see above): what ufw lists afterwards does
    let (_, out) = ufw(&["--force", "delete", "allow", r]);
    if !status_rules(&ufw_status()?).contains(r) {
        return Ok(true);
    }
    eprintln!(
        "firewall: {} is still listed after deleting it ({}); deleting it by number",
        r,
        crate::sys::last_line(&out)
    );
    let (_, num) = ufw(&["status", "numbered"]);
    for n in numbered(&num, r) {
        ufw_logged(&["--force", "delete", &n.to_string()]);
    }
    Ok(!status_rules(&ufw_status()?).contains(r))
}

/// The port ranges the panel gives Kanki's cores (WireGuard/AmneziaWG, Hysteria2) and the system's outgoing range (an
/// older version took users' own UDP flows for services and opened their ports): an unused open rule in them was left
/// by Kanki, not opened by hand
pub(super) fn kanki_range(r: &str) -> bool {
    // the cores' and the tunnels' ports here are all UDP: a TCP rule in the same numbers was opened by someone else
    if !r.ends_with("/udp") {
        return false;
    }
    let Some(p) = r.split('/').next().and_then(|p| p.parse::<u16>().ok()) else {
        return false;
    };
    OUTGOING.contains(&p)
        || [(8444, 8499), (30000, 30999), (4000, 4299), (24300, 24399)]
            .iter()
            .any(|(a, b)| (*a..=*b).contains(&p))
}

/// how long one ufw command may take (it waits for the xtables lock of another program)
pub(super) const UFW_SECS: u64 = 60;

/// `ufw args...` as an argument list (never through a shell), with a time limit. Every command to ufw goes through here
pub(super) fn ufw(args: &[&str]) -> (bool, String) {
    #[cfg(test)]
    if let Some(answer) = tests::fake_ufw(args) {
        return answer;
    }
    crate::sys::run("ufw", args, UFW_SECS)
}

/// The same; a failure is logged. Whether it worked
pub(super) fn ufw_logged(args: &[&str]) -> bool {
    let (ok, out) = ufw(args);
    if !ok {
        eprintln!(
            "firewall: ufw {} failed: {}",
            args.join(" "),
            crate::sys::last_line(&out)
        );
    }
    ok
}

/// `ufw status`. An error when ufw does not answer (another program holds its lock, out of time): that is not «off»
pub(super) fn ufw_status() -> Result<String, String> {
    let (ok, out) = ufw(&["status"]);
    if ok {
        return Ok(out);
    }
    Err(format!(
        "ufw status failed: {}",
        crate::sys::last_line(&out)
    ))
}

/// Allow `r` ("443/tcp") in ufw: false (and logged) when ufw refused it
pub(super) fn ufw_allow(r: &str) -> bool {
    valid_rule(r) && ufw_logged(&["allow", r])
}

/// Delete the allow rule `r` from ufw (a removed service's port) when ufw is installed; false (and logged) when
/// it is still there
pub fn delete_rule(r: &str) -> bool {
    if !ufw_here() {
        return true;
    }
    if protected(r, &ssh_ports()) {
        eprintln!("firewall: {} is SSH: it stays open", r);
        return false;
    }
    match ufw_delete(r) {
        Ok(true) => true,
        Ok(false) => {
            eprintln!("firewall: {} could not be deleted from ufw", r);
            false
        }
        Err(e) => {
            eprintln!("firewall: is {} deleted? {}", r, e);
            false
        }
    }
}

/// Allow `r` when ufw is installed and on (a moved port of a core): with ufw off nothing is closed anyway
pub fn allow_if_active(r: &str) -> bool {
    if !valid_rule(r) {
        eprintln!("firewall: {:?} is not a rule", r);
        return false;
    }
    // (ufw notes a rule while it is off as well)
    !ufw_here() || ufw_active() == Ok(false) || ufw_allow(r)
}

pub(super) fn ufw_here() -> bool {
    #[cfg(test)]
    if tests::fake_ufw(&["version"]).is_some() {
        return true;
    }
    crate::sys::have("ufw")
}

pub(super) fn ufw_active() -> Result<bool, String> {
    ufw_status().map(|s| is_active(&s))
}

/// `ufw status` says it is on
pub(super) fn is_active(status: &str) -> bool {
    status.lines().any(|l| l.trim() == "Status: active")
}

pub(super) fn install_ufw() -> bool {
    crate::sys::apt_ensure("firewall", "ufw", ufw_here)
}
