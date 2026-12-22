//! The running Xray, changed through its own API, so that a change disconnects nobody it is not about: users that come
//! and go (a purchase, a renewal, an account that ended), the device limit, whole inbounds and outbounds, and the
//! routing rules in front of the config's own.
//!
//! 4.3: every answer is read. `xray api adu` and `rmu` end with 0 also when they changed nobody («Added 0 user(s) in
//! total.»): the panel asked for an add Xray could not build (the inbound came without its port), took the 0 for a
//! success, and a new or renewed account, or one the device limit let back in, stayed out until Xray's next restart.
//! `verify` compares what runs with what should, so nothing of the kind can go unseen again.
use super::{last_line, remove_logged, run, running, running_conf, write_req, xray_pid};
use super::{API_PORT, BIN, QUICK, UNIT};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Users named in one call
const BATCH: usize = 200;
/// Seconds one call may take inside Xray's command (its own default is 3: too short for a long list on a busy server)
const API_SECS: &str = "--timeout=12";
/// How often the running users are compared with the config
const VERIFY_EVERY: Duration = Duration::from_secs(60);

/// `kanki-xray api <cmd> --server=127.0.0.1:<API_PORT> <args>`
pub(super) fn api(cmd: &str, args: &[&str]) -> (bool, String) {
    let server = format!("--server=127.0.0.1:{}", API_PORT);
    let mut a = vec!["api", cmd, server.as_str(), API_SECS];
    a.extend_from_slice(args);
    run(BIN, &a, QUICK)
}

/// Xray's API and the files it reads are used by one caller at a time (a deploy, the device limit, the routing rules):
/// one could otherwise add a user back the other just took out
pub(super) fn api_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// How many users a call really changed («Added 2 user(s) in total.»); None when the answer does not say
fn counted(out: &str, word: &str) -> Option<usize> {
    out.lines().rev().find_map(|l| {
        l.trim()
            .strip_prefix(word)?
            .trim()
            .strip_suffix("user(s) in total.")?
            .trim()
            .parse()
            .ok()
    })
}

/// Why Xray refused something, in its own words
fn refusal(out: &str) -> String {
    out.lines()
        .map(str::trim)
        .find(|l| {
            l.contains("rpc error") || l.starts_with("failed") || l.starts_with("unsupported")
        })
        .unwrap_or_else(|| last_line(out))
        .chars()
        .take(300)
        .collect()
}

/// «User u7 not found.» in any protocol's wording (an inbound that is not there is «handler not found»: an error)
fn absent_user(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    l.contains("rpc error") && l.contains("user u") && l.contains("not found")
}

/// Was every one of the `asked` users taken out, or not there to begin with?
fn removed_all(ok: bool, out: &str, asked: usize) -> bool {
    let absent = out.lines().filter(|l| absent_user(l)).count();
    ok && counted(out, "Removed").is_some_and(|n| n + absent >= asked)
}

/// Takes users out of one inbound; one that is not there is fine. Blocking, like everything below.
fn remove_users(tag: &str, emails: &[String]) -> Result<(), String> {
    let t = format!("-tag={}", tag);
    for chunk in emails.chunks(BATCH) {
        let mut a = vec![t.as_str()];
        a.extend(chunk.iter().map(String::as_str));
        let (ok, out) = api("rmu", &a);
        if !removed_all(ok, &out, chunk.len()) {
            return Err(format!(
                "taking {} user(s) out of {}: {}",
                chunk.len(),
                tag,
                refusal(&out)
            ));
        }
    }
    Ok(())
}

fn tag_of(x: &Value) -> &str {
    x["tag"].as_str().unwrap_or("")
}

/// The clients of an inbound that Xray's API can name: (email, client)
fn clients_of(ib: &Value) -> impl Iterator<Item = (&str, &Value)> {
    ib["settings"]["clients"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| Some((c["email"].as_str()?, c)))
}

/// `ib` with only the clients `keep` picks
fn with_clients(ib: &Value, keep: &dyn Fn(&str) -> bool) -> Value {
    let mut ib = ib.clone();
    if let Some(a) = ib["settings"]["clients"].as_array_mut() {
        a.retain(|c| c["email"].as_str().is_some_and(keep));
    }
    ib
}

/// What `adu` takes: the inbounds of `conf`, each one whole (Xray builds the inbound before it reads its users: without
/// its port, or Shadowsocks' method and key, it adds nobody), with only the clients `who(tag, email)` picks. With it the
/// names by inbound
fn add_request(
    conf: &Value,
    who: &dyn Fn(&str, &str) -> bool,
) -> (Vec<Value>, BTreeMap<String, Vec<String>>) {
    let mut ibs = vec![];
    let mut names = BTreeMap::new();
    for ib in conf["inbounds"].as_array().into_iter().flatten() {
        let tag = tag_of(ib);
        let mine: Vec<String> = clients_of(ib)
            .map(|(e, _)| e)
            .filter(|e| !tag.is_empty() && who(tag, e))
            .map(str::to_string)
            .collect();
        if !mine.is_empty() {
            ibs.push(with_clients(ib, &|e| mine.iter().any(|m| m == e)));
            names.insert(tag.to_string(), mine);
        }
    }
    (ibs, names)
}

/// Puts the clients of `conf` that `who(tag, email)` picks into the running Xray, all of them or an error
fn add_users(conf: &Value, who: &dyn Fn(&str, &str) -> bool) -> Result<(), String> {
    let (ibs, names) = add_request(conf, who);
    let n: usize = names.values().map(Vec::len).sum();
    if n == 0 {
        return Ok(());
    }
    // one that is there already (from a change that ended half way) would be refused: it is put in anew
    for (tag, emails) in &names {
        remove_users(tag, emails)?;
    }
    let file = write_req("adu.json", &json!({ "inbounds": ibs }))?;
    let (ok, out) = api("adu", &[&file]);
    remove_logged(&file);
    match counted(&out, "Added") {
        Some(k) if ok && k == n => Ok(()),
        k => Err(format!(
            "putting {} user(s) in: {} went in: {}",
            n,
            k.unwrap_or(0),
            refusal(&out)
        )),
    }
}

/// One call with a request file, whose failure ends the command with an error (`adi`, `ado`, `adrules`)
fn send(cmd: &str, file: &str, body: &Value) -> Result<(), String> {
    let path = write_req(file, body)?;
    let (ok, out) = api(cmd, &[&path]);
    remove_logged(&path);
    if ok {
        Ok(())
    } else {
        Err(format!("{}: {}", cmd, refusal(&out)))
    }
}

/// Takes inbounds (`rmi`) or outbounds (`rmo`) out by their tags
fn drop_tags(cmd: &str, tags: &[&str]) -> Result<(), String> {
    if tags.is_empty() {
        return Ok(());
    }
    let (ok, out) = api(cmd, tags);
    if ok {
        Ok(())
    } else {
        Err(format!("{} {}: {}", cmd, tags.join(" "), refusal(&out)))
    }
}

// ------------------------------------------------------------------ one config into another

/// `v` (an object) without `keys`
fn without(v: &Value, keys: &[&str]) -> Map<String, Value> {
    let mut m = v.as_object().cloned().unwrap_or_default();
    for k in keys {
        m.remove(*k);
    }
    m
}

/// The entries of a list by their tags; None when one has no tag of its own (it could not be named)
fn by_tag(list: &Value) -> Option<Vec<(&str, &Value)>> {
    let v: Vec<(&str, &Value)> = list.as_array()?.iter().map(|x| (tag_of(x), x)).collect();
    let tags: HashSet<&str> = v.iter().map(|x| x.0).collect();
    (tags.len() == v.len() && !tags.contains("")).then_some(v)
}

/// What takes the running config to the new one without a restart
#[derive(Default, Debug, PartialEq)]
struct Plan<'a> {
    /// inbounds that go, or go and come back changed
    drop_in: Vec<&'a str>,
    add_in: Vec<&'a Value>,
    drop_out: Vec<&'a str>,
    add_out: Vec<&'a Value>,
    /// (inbound, user) of the inbounds that stay: out, and in
    gone: Vec<(&'a str, &'a str)>,
    new: Vec<(&'a str, &'a str)>,
    /// the routing rules or balancers changed
    rules: bool,
}

/// The steps from `old` to `new`; None when they differ in something only a restart brings in (logging, policies, DNS,
/// the routing's domain strategy, the default outbound)
fn plan<'a>(old: &'a Value, new: &'a Value) -> Option<Plan<'a>> {
    const LISTS: &[&str] = &["inbounds", "outbounds", "routing"];
    const RULES: &[&str] = &["rules", "balancers"];
    if without(old, LISTS) != without(new, LISTS)
        || without(&old["routing"], RULES) != without(&new["routing"], RULES)
    {
        return None;
    }
    let mut p = Plan {
        rules: RULES
            .iter()
            .any(|k| old["routing"][*k] != new["routing"][*k]),
        ..Plan::default()
    };
    let (oi, ni) = (by_tag(&old["inbounds"])?, by_tag(&new["inbounds"])?);
    for (tag, a) in &oi {
        match ni.iter().find(|x| x.0 == *tag).map(|x| x.1) {
            Some(b) if with_clients(a, &|_| false) == with_clients(b, &|_| false) => {
                p.gone.extend(
                    clients_of(a)
                        .filter(|x| !clients_of(b).any(|y| y == *x))
                        .map(|x| (*tag, x.0)),
                );
                p.new.extend(
                    clients_of(b)
                        .filter(|x| !clients_of(a).any(|y| y == *x))
                        .map(|x| (*tag, x.0)),
                );
            }
            Some(b) => {
                p.drop_in.push(tag);
                p.add_in.push(b);
            }
            None => p.drop_in.push(tag),
        }
    }
    p.add_in.extend(
        ni.iter()
            .filter(|x| !oi.iter().any(|y| y.0 == x.0))
            .map(|x| x.1),
    );
    let (oo, no) = (by_tag(&old["outbounds"])?, by_tag(&new["outbounds"])?);
    // the first one takes every connection without a rule of its own
    if oo.first() != no.first() {
        return None;
    }
    for (tag, a) in &oo {
        match no.iter().find(|x| x.0 == *tag).map(|x| x.1) {
            Some(b) if *a == b => {}
            Some(b) => {
                p.drop_out.push(tag);
                p.add_out.push(b);
            }
            None => p.drop_out.push(tag),
        }
    }
    p.add_out.extend(
        no.iter()
            .filter(|x| !oo.iter().any(|y| y.0 == x.0))
            .map(|x| x.1),
    );
    Some(p)
}

/// Takes the running Xray from `old` to `new`. Ok(true) = done, nobody it is not about was disconnected; Ok(false) =
/// only a restart brings this change in; Err = it stopped half way, a restart puts it right. The caller holds `api_lock`.
pub(super) fn change(old: &Value, new: &Value) -> Result<bool, String> {
    let Some(p) = plan(old, new) else {
        return Ok(false);
    };
    let out_ids = held_out();
    let allowed = |e: &str| !user_id(e).is_some_and(|id| out_ids.contains(&id));
    drop_tags("rmi", &p.drop_in)?;
    // an outbound that changed goes and comes back; one that is no longer there goes once no rule names it
    let (changed, over): (Vec<&str>, Vec<&str>) = p
        .drop_out
        .iter()
        .copied()
        .partition(|t| p.add_out.iter().any(|o| tag_of(o) == *t));
    drop_tags("rmo", &changed)?;
    if !p.add_out.is_empty() {
        send("ado", "ado.json", &json!({ "outbounds": p.add_out }))?;
    }
    // a user that is in no inbound any more is revoked (one with a new key is not); one that came back no longer is
    let still: BTreeSet<&str> = new["inbounds"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|ib| clients_of(ib).map(|c| c.0))
        .collect();
    note_revoked(
        old["inbounds"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|ib| clients_of(ib).map(|c| c.0)),
        &still,
    );
    load_rules(&new["routing"], p.rules)?;
    drop_tags("rmo", &over)?;
    if !p.add_in.is_empty() {
        let ibs: Vec<Value> = p
            .add_in
            .iter()
            .map(|ib| with_clients(ib, &allowed))
            .collect();
        send("adi", "adi.json", &json!({ "inbounds": ibs }))?;
    }
    let mut gone: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (tag, e) in &p.gone {
        gone.entry(tag).or_default().push(e.to_string());
    }
    for (tag, emails) in &gone {
        remove_users(tag, emails)?;
    }
    add_users(new, &|tag, e| p.new.contains(&(tag, e)) && allowed(e))?;
    end_connections(old, &p.gone);
    Ok(true)
}

/// Ends the open TCP connections of users whose key was just taken out: Xray itself lets a running download go on to its
/// end after its user is gone. Only connections from an address of the user's own can be told apart (through a tunnel or
/// the CDN many users share one); whoever else is behind that address connects again by itself
fn end_connections(conf: &Value, gone: &[(&str, &str)]) {
    let mut by_user: BTreeMap<i64, BTreeSet<u64>> = BTreeMap::new();
    for (tag, e) in gone {
        let port = conf["inbounds"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|ib| tag_of(ib) == *tag)
            .and_then(|ib| ib["port"].as_u64());
        if let (Some(id), Some(port)) = (user_id(e), port) {
            by_user.entry(id).or_default().insert(port);
        }
    }
    for (id, ports) in by_user {
        for ip in super::meter::addresses_of(id)
            .iter()
            .filter(|ip| own_address(ip))
        {
            // `ss` takes a bare IPv6 address for a host and a port
            let dst = if ip.contains(':') {
                format!("[{}]", ip)
            } else {
                ip.clone()
            };
            for port in &ports {
                let sport = format!(":{}", port);
                let (ok, out) = run(
                    "ss",
                    &[
                        "-K",
                        "-tn",
                        "state",
                        "established",
                        "dst",
                        &dst,
                        "sport",
                        "=",
                        &sport,
                    ],
                    QUICK,
                );
                if !ok {
                    warn_once("open connections cannot be ended", last_line(&out));
                    return;
                }
            }
        }
    }
}

/// An address on the internet (a tunnel or a proxy on this server connects from a private one)
fn own_address(ip: &str) -> bool {
    match ip.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(a)) => {
            !(a.is_private() || a.is_loopback() || a.is_link_local() || a.is_unspecified())
        }
        Ok(std::net::IpAddr::V6(a)) => {
            !(a.is_loopback() || a.is_unspecified() || (a.segments()[0] & 0xfe00) == 0xfc00)
        }
        Err(_) => false,
    }
}

/// The users an inbound of the running Xray has, by name
fn running_users(tag: &str) -> Result<BTreeSet<String>, String> {
    let t = format!("-tag={}", tag);
    let (ok, out) = api("inbounduser", &[&t]);
    if !ok {
        return Err(format!("the users of {}: {}", tag, refusal(&out)));
    }
    // (an inbound without users answers with an empty object)
    let v: Value = serde_json::from_str(json_part(&out))
        .map_err(|e| format!("the users of {}: {}", tag, e))?;
    Ok(v["users"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|u| u["email"].as_str().map(str::to_string))
        .collect())
}

/// The JSON of an answer (Xray's command may write a warning line before it)
fn json_part(out: &str) -> &str {
    out.find('{').map(|i| &out[i..]).unwrap_or(out)
}

/// What the running Xray has that `conf` does not, and the other way round, by inbound: (not there, too many)
type Off = BTreeMap<String, (Vec<String>, Vec<String>)>;

fn differences(
    conf: &Value,
    out_ids: &HashSet<i64>,
    has: &dyn Fn(&str) -> Result<BTreeSet<String>, String>,
) -> Result<Off, String> {
    let mut off = Off::new();
    for ib in conf["inbounds"].as_array().into_iter().flatten() {
        let tag = tag_of(ib);
        if tag.is_empty() || !ib["settings"]["clients"].is_array() {
            continue;
        }
        let want: BTreeSet<String> = clients_of(ib)
            .map(|c| c.0)
            .filter(|e| !user_id(e).is_some_and(|id| out_ids.contains(&id)))
            .map(str::to_string)
            .collect();
        let have = has(tag)?;
        let missing: Vec<String> = want.difference(&have).cloned().collect();
        let extra: Vec<String> = have.difference(&want).cloned().collect();
        if !missing.is_empty() || !extra.is_empty() {
            off.insert(tag.to_string(), (missing, extra));
        }
    }
    Ok(off)
}

/// Compares the users of the running Xray with its config (less those the device limit holds out) and puts what differs
/// right, at most once a minute. The one check that does not trust what this program believes it did. Blocking.
pub(super) fn verify() -> Result<(), String> {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < VERIFY_EVERY) {
            return Ok(());
        }
        *last = Some(Instant::now());
    }
    let _api = api_lock();
    // read only now: a deploy that held the lock may just have written a new one
    let conf = &running_conf();
    let off = differences(conf, &held_out(), &running_users)?;
    if off.is_empty() {
        return Ok(());
    }
    for (tag, (_, extra)) in off.iter().filter(|x| !x.1 .1.is_empty()) {
        remove_users(tag, extra)?;
    }
    add_users(conf, &|tag, e| {
        off.get(tag)
            .is_some_and(|(missing, _)| missing.iter().any(|m| m == e))
    })?;
    let n: usize = off.values().map(|(m, x)| m.len() + x.len()).sum();
    eprintln!(
        "xray: {} user entries of the running Xray did not match its config: put right ({})",
        n,
        off.iter()
            .map(|(t, (m, x))| format!("{}: {} missing, {} too many", t, m.len(), x.len()))
            .collect::<Vec<_>>()
            .join("; ")
    );
    Ok(())
}

// ------------------------------------------------------------------ revoked users and the routing rules

/// Users revoked live (deleted, disabled, out of days or volume) while this Xray process runs: a routing rule sends
/// anything new of theirs to `block` (a new connection, a stream inside an open mux connection). A restart clears it:
/// the restarted Xray does not know them at all.
fn revoked() -> &'static Mutex<(BTreeSet<String>, String)> {
    static R: Mutex<(BTreeSet<String>, String)> = Mutex::new((BTreeSet::new(), String::new()));
    &R
}

/// Of the users `had` before, those in no inbound any more are revoked; one that is back is not
fn note_revoked<'a>(had: impl Iterator<Item = &'a str>, still: &BTreeSet<&str>) {
    let pid = xray_pid();
    let mut r = revoked().lock().unwrap_or_else(|e| e.into_inner());
    if r.1 != pid {
        r.0.clear();
        r.1 = pid;
    }
    r.0.extend(
        had.filter(|e| !still.contains(e))
            .map(|e| e.to_string())
            .collect::<Vec<_>>(),
    );
    r.0.retain(|e| !still.contains(e.as_str()));
}

/// The extra devices dropped now: (user, address)
fn ip_drop() -> &'static Mutex<Vec<(i64, String)>> {
    static D: Mutex<Vec<(i64, String)>> = Mutex::new(Vec::new());
    &D
}

/// Device limit: extra devices of a user on this server, dropped by address (user, source IP) with a routing rule in
/// front of the config's own rules, live (nobody is disconnected). A restart of Xray loads the config's rules alone, so
/// they are put in again. Blocking.
pub fn set_ip_blocks(list: &[(i64, String)]) {
    let mut want: Vec<(i64, String)> = list
        .iter()
        .filter(|(_, ip)| ip.parse::<std::net::IpAddr>().is_ok())
        .cloned()
        .collect();
    want.sort();
    *ip_drop().lock().unwrap_or_else(|e| e.into_inner()) = want;
    if !std::path::Path::new(UNIT).exists() || !running() {
        return;
    }
    let _api = api_lock();
    if let Err(e) = load_rules(&running_conf()["routing"], false) {
        warn_once("the device limit cannot drop extra devices", &e);
    }
}

/// The rules in force: (dropped devices, revoked users, Xray's process)
type Loaded = (Vec<(i64, String)>, Vec<String>, String);

/// Must the rules be loaded? `last` = None: this program does not know what the running Xray has (it was started after
/// it: rules of revoked users may still be in there, and one of them may have come back)
fn rules_due(last: Option<&Loaded>, want: &Loaded, changed: bool) -> bool {
    match last {
        None => true,
        Some(l) if l.2 != want.2 => changed || !want.0.is_empty() || !want.1.is_empty(),
        Some(l) => changed || l != want,
    }
}

/// Loads the rules of the revoked users and of the dropped devices in front of `routing`'s own (`changed`: those are new
/// too). The caller holds `api_lock`.
fn load_rules(routing: &Value, changed: bool) -> Result<(), String> {
    static LAST: Mutex<Option<Loaded>> = Mutex::new(None);
    let pid = xray_pid();
    let gone: Vec<String> = {
        let r = revoked().lock().unwrap_or_else(|e| e.into_inner());
        if r.1 == pid {
            r.0.iter().cloned().collect()
        } else {
            vec![]
        }
    };
    let drops = ip_drop().lock().unwrap_or_else(|e| e.into_inner()).clone();
    let want: Loaded = (drops, gone, pid);
    let due = rules_due(
        LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref(),
        &want,
        changed,
    );
    if due {
        let all = with_blocks(routing, &want.0, &want.1);
        send("adrules", "rules.json", &json!({ "routing": all }))?;
    }
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(want);
    Ok(())
}

/// The config's routing with a rule for each revoked user and dropped (user, address) in front (all of them are loaded
/// again at once: Xray replaces the whole list)
fn with_blocks(routing: &Value, list: &[(i64, String)], revoked: &[String]) -> Value {
    let mut r = if routing.is_object() {
        routing.clone()
    } else {
        json!({})
    };
    let mut rules: Vec<Value> = vec![];
    // 3.72: revoked users first: nothing new of theirs leaves this server
    if !revoked.is_empty() {
        rules.push(json!({ "type": "field", "ruleTag": "krevoked", "user": revoked, "outboundTag": "block" }));
    }
    rules.extend(list.iter().map(|(id, ip)| json!({ "type": "field", "ruleTag": format!("klimit-{}-{}", id, ip), "user": [format!("u{}", id)], "source": [ip], "outboundTag": "block" })));
    rules.extend(routing["rules"].as_array().cloned().unwrap_or_default());
    r["rules"] = json!(rules);
    r
}

// ------------------------------------------------------------------ the device limit

/// «u7» → 7
pub(super) fn user_id(email: &str) -> Option<i64> {
    email.strip_prefix('u')?.parse().ok()
}

/// The users the device limit took out of the running Xray, and the process that was for
#[derive(Default)]
struct Blocked {
    out: HashSet<i64>,
    pid: String,
}

fn blocked() -> &'static Mutex<Blocked> {
    static B: std::sync::OnceLock<Mutex<Blocked>> = std::sync::OnceLock::new();
    B.get_or_init(Default::default)
}

/// The users held out of the running process now
fn held_out() -> HashSet<i64> {
    let pid = xray_pid();
    let b = blocked().lock().unwrap_or_else(|e| e.into_inner());
    if b.pid == pid {
        b.out.clone()
    } else {
        HashSet::new()
    }
}

/// The same line is logged once until something else goes wrong
pub(super) fn warn_once(what: &str, why: &str) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let line = format!("{} ({})", what, why);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != line {
        eprintln!("xray: {}", line);
        *last = line;
    }
}

/// Device limit: exactly these users are out of the running Xray (no new connection gets in), taken out and put back
/// with Xray's own API, so nobody else is disconnected. A restart of Xray brings every user back from the config, so they
/// are taken out again. What fails is tried again on the next round. Blocking.
pub fn set_blocked(want: &[i64]) {
    if !std::path::Path::new(UNIT).exists() || !running() {
        return;
    }
    let _api = api_lock();
    let want: HashSet<i64> = want.iter().copied().collect();
    let pid = xray_pid();
    let (take, give) = {
        let mut b = blocked().lock().unwrap_or_else(|e| e.into_inner());
        if b.pid != pid {
            b.out.clear();
            b.pid = pid;
        }
        (
            want.difference(&b.out).copied().collect::<HashSet<i64>>(),
            b.out.difference(&want).copied().collect::<HashSet<i64>>(),
        )
    };
    if take.is_empty() && give.is_empty() {
        return;
    }
    let conf = running_conf();
    let out = |ids: &HashSet<i64>| -> Result<(), String> {
        for (tag, names) in add_request(&conf, &|_, e| {
            user_id(e).is_some_and(|id| ids.contains(&id))
        })
        .1
        {
            remove_users(&tag, &names)?;
        }
        Ok(())
    };
    match out(&take) {
        Ok(()) => blocked()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .out
            .extend(take),
        Err(e) => warn_once("the device limit cannot take users out", &e),
    }
    match add_users(&conf, &|_, e| {
        user_id(e).is_some_and(|id| give.contains(&id))
    }) {
        Ok(()) => blocked()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .out
            .retain(|id| !give.contains(id)),
        Err(e) => warn_once("the device limit cannot let users back in", &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Value {
        json!({ "log": {"loglevel": "warning"}, "inbounds": [
            { "tag": "vless-1", "protocol": "vless", "port": 443, "settings": { "clients": [{ "id": "a", "email": "u7" }, { "id": "b", "email": "u8" }], "decryption": "none" } },
            { "tag": "ss-1", "protocol": "shadowsocks", "port": 8388, "settings": { "method": "m", "password": "k", "clients": [{ "password": "p", "email": "u7" }] } }
        ], "outbounds": [{ "tag": "direct", "protocol": "freedom" }, { "tag": "block", "protocol": "blackhole" }],
        "routing": { "domainStrategy": "AsIs", "rules": [{ "type": "field", "ip": ["127.0.0.0/8"], "outboundTag": "block" }] } })
    }

    /// The bug of 3.72–4.2: these are Xray's real answers. An add that put nobody in ended with 0 and passed for done.
    #[test]
    fn an_answer_that_changed_nobody_is_not_a_success() {
        let none = "processing inbound: in-a\nfailed to build config: infra/conf: Listen on AnyIP but no Port(s) set in InboundDetour.\nAdded 0 user(s) in total.\n";
        assert_eq!(counted(none, "Added"), Some(0));
        assert!(refusal(none).contains("no Port(s) set"));
        let two = "processing inbound: in-a\nadd user: u2\nresult: ok\nprocessing inbound: in-b\nadd user: u2\nresult: ok\nAdded 2 user(s) in total.\n";
        assert_eq!(counted(two, "Added"), Some(2));
        assert_eq!(counted("failed to dial 127.0.0.1:10085", "Added"), None);
        // removals: not there is fine, no such inbound or no answer is not
        let gone = "remove user: u2\nremove user: u99\nrpc error: code = Unknown desc = proxy/vless: User u99 not found.\nRemoved 1 user(s) in total.\n";
        assert!(removed_all(true, gone, 2) && !removed_all(true, gone, 3));
        let ss = "remove user: u99\nrpc error: code = Unknown desc = proxy/shadowsocks_2022: user u99 not found\nRemoved 0 user(s) in total.\n";
        assert!(removed_all(true, ss, 1));
        let no_inbound = "remove user: u2\nrpc error: code = Unknown desc = app/proxyman/command: failed to get handler: in-x > app/proxyman/inbound: handler not found: in-x\nRemoved 0 user(s) in total.\n";
        assert!(!removed_all(true, no_inbound, 1));
        assert!(!removed_all(false, "failed to dial 127.0.0.1:10085", 1));
    }

    #[test]
    fn an_add_carries_the_whole_inbound_and_only_the_new_users() {
        let c = base();
        let (ibs, names) = add_request(&c, &|_, e| e == "u7");
        assert_eq!(ibs.len(), 2);
        // Xray cannot build an inbound without these
        assert_eq!(
            (ibs[0]["port"].as_u64(), ibs[1]["port"].as_u64()),
            (Some(443), Some(8388))
        );
        assert_eq!(
            (
                ibs[0]["settings"]["decryption"].as_str(),
                ibs[1]["settings"]["method"].as_str()
            ),
            (Some("none"), Some("m"))
        );
        assert_eq!(
            ibs[0]["settings"]["clients"],
            json!([{ "id": "a", "email": "u7" }])
        );
        assert_eq!(names["vless-1"], vec!["u7"]);
        assert!(add_request(&c, &|_, _| false).0.is_empty());
        assert!(add_request(&Value::Null, &|_, _| true).0.is_empty());
    }

    #[test]
    fn users_come_and_go_without_a_restart() {
        let (a, mut b) = (base(), base());
        // u7 gone, u9 new, u8 with a new key
        b["inbounds"][0]["settings"]["clients"] =
            json!([{ "id": "c", "email": "u8" }, { "id": "d", "email": "u9" }]);
        b["inbounds"][1]["settings"]["clients"] = json!([]);
        let p = plan(&a, &b).unwrap();
        assert_eq!(
            p.gone,
            vec![("vless-1", "u7"), ("vless-1", "u8"), ("ss-1", "u7")]
        );
        assert_eq!(p.new, vec![("vless-1", "u8"), ("vless-1", "u9")]);
        assert!(p.drop_in.is_empty() && p.add_in.is_empty() && !p.rules);
        // nothing changed: nothing to do
        assert_eq!(plan(&a, &a), Some(Plan::default()));
    }

    /// 4.3: an inbound that is added, changed or removed no longer restarts Xray for everyone on the others
    #[test]
    fn inbounds_outbounds_and_rules_change_live_the_rest_needs_a_restart() {
        let (a, mut b) = (base(), base());
        b["inbounds"][1]["port"] = json!(8389);
        b["inbounds"].as_array_mut().unwrap().push(
            json!({ "tag": "ws-1", "protocol": "vless", "port": 80, "settings": { "clients": [] } }),
        );
        b["outbounds"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "tag": "warp", "protocol": "wireguard" }));
        b["routing"]["rules"] = json!([]);
        let p = plan(&a, &b).unwrap();
        assert_eq!(p.drop_in, vec!["ss-1"]);
        assert_eq!(
            p.add_in.iter().map(|x| tag_of(x)).collect::<Vec<_>>(),
            vec!["ss-1", "ws-1"]
        );
        assert_eq!(
            p.add_out.iter().map(|x| tag_of(x)).collect::<Vec<_>>(),
            vec!["warp"]
        );
        assert!(p.rules && p.gone.is_empty() && p.new.is_empty() && p.drop_out.is_empty());
        // and back
        let p = plan(&b, &a).unwrap();
        assert_eq!(p.drop_in, vec!["ss-1", "ws-1"]);
        assert_eq!(p.drop_out, vec!["warp"]);
        for (path, v) in [
            ("/log/loglevel", json!("debug")),
            ("/routing/domainStrategy", json!("IPIfNonMatch")),
            ("/outbounds/0/protocol", json!("blackhole")),
            ("/inbounds/0/tag", json!("")),
        ] {
            let mut c = base();
            *c.pointer_mut(path).unwrap() = v;
            assert!(plan(&a, &c).is_none(), "{}", path);
        }
        assert!(plan(&Value::Null, &a).is_none());
    }

    #[test]
    fn what_runs_is_compared_with_what_should() {
        let c = base();
        let has = |tag: &str| -> Result<BTreeSet<String>, String> {
            Ok(if tag == "vless-1" {
                ["u7", "u66"].iter().map(|x| x.to_string()).collect()
            } else {
                BTreeSet::new()
            })
        };
        let off = differences(&c, &HashSet::new(), &has).unwrap();
        assert_eq!(
            off["vless-1"],
            (vec!["u8".to_string()], vec!["u66".to_string()])
        );
        assert_eq!(off["ss-1"], (vec!["u7".to_string()], vec![]));
        // the device limit holds u7 and u8 out: they are not missing, and one that is in is too many
        let off = differences(&c, &[7, 8].into_iter().collect(), &has).unwrap();
        assert_eq!(off["vless-1"].0, Vec::<String>::new());
        assert_eq!(off["vless-1"].1, vec!["u66", "u7"]);
        assert!(!off.contains_key("ss-1"));
        // an API that does not answer is an error, never «nobody is there»
        assert!(differences(&c, &HashSet::new(), &|_| Err("no answer".into())).is_err());
        assert_eq!(
            json_part("2026/12/22 [Warning] x\n{\"users\":[]}"),
            "{\"users\":[]}"
        );
    }

    /// 4.3: a rule of a revoked user outlived the program that made it (an update of the panel): the user renewed, came
    /// back into Xray, and was still blocked by the old rule
    #[test]
    fn rules_of_an_earlier_run_are_replaced_once() {
        let none = |pid: &str| (vec![], vec![], pid.to_string());
        assert!(rules_due(None, &none("10"), false));
        assert!(!rules_due(Some(&none("10")), &none("10"), false));
        assert!(rules_due(Some(&none("10")), &none("10"), true));
        // Xray restarted: it has the config's own rules, only ours are missing
        assert!(!rules_due(Some(&none("10")), &none("11"), false));
        let one = (vec![], vec!["u7".to_string()], "11".to_string());
        assert!(rules_due(Some(&none("10")), &one, false));
        assert!(rules_due(Some(&one), &none("11"), false));
    }

    #[test]
    fn blocks_stand_in_front_of_the_configs_own_rules() {
        let r = with_blocks(
            &base()["routing"],
            &[(8, "5.6.7.8".to_string())],
            &["u7".to_string()],
        );
        let rules = r["rules"].as_array().unwrap();
        assert_eq!(
            (
                rules[0]["ruleTag"].as_str(),
                rules[0]["user"][0].as_str(),
                rules[0]["outboundTag"].as_str()
            ),
            (Some("krevoked"), Some("u7"), Some("block"))
        );
        assert_eq!(
            (rules[1]["user"][0].as_str(), rules[1]["source"][0].as_str()),
            (Some("u8"), Some("5.6.7.8"))
        );
        assert_eq!(rules[2]["ip"][0], "127.0.0.0/8");
        assert_eq!(r["domainStrategy"], "AsIs");
    }
}
