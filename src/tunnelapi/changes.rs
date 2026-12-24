//! What a change of a tunnel really was, for the panel's events: the controller's copy before and after it, compared
use super::{Snapshot, Tunnel};
use crate::App;
use serde_json::{json, Value};

/// What is different between two copies of one tunnel (None = nothing): `why` lists new | deleted | on | off | port |
/// ends | transport | carries | config | name, the first being what the change is called; a changed port also says
/// `from` and `to`
pub(super) fn change_of(old: Option<&Tunnel>, new: Option<&Tunnel>) -> Option<Value> {
    let (o, n) = match (old, new) {
        (None, None) => return None,
        (None, Some(n)) => return Some(json!({ "name": n.name, "why": ["new"] })),
        (Some(o), None) => return Some(json!({ "name": o.name, "why": ["deleted"] })),
        (Some(o), Some(n)) => (o, n),
    };
    // an AmneziaWG tunnel keeps its own port and the ports it carries in its own part
    let awg = |t: &Tunnel, keys: &[&str]| -> Vec<Value> {
        let part = t.awg.clone().unwrap_or(Value::Null);
        keys.iter().map(|k| part[*k].clone()).collect()
    };
    let port = |t: &Tunnel| match awg(t, &["port"])[0].as_u64() {
        Some(p) if t.port == 0 => p,
        _ => u64::from(t.port),
    };
    let carried = ["fwd_tcp", "fwd_udp", "fwd_target", "routes", "src_routes"];
    let rest = |t: &Tunnel| {
        let mut own = t.awg.clone().unwrap_or(Value::Null);
        if let Some(own) = own.as_object_mut() {
            own.retain(|k, _| k != "port" && !carried.contains(&k.as_str()));
        }
        let text = [&t.sni, &t.host, &t.path, &t.dial, &t.bind, &t.fec];
        json!([text, t.conns, t.frag, t.dup, t.fwd, own])
    };
    let mut why = vec![];
    if o.enabled != n.enabled {
        why.push(if n.enabled { "on" } else { "off" });
    }
    if port(o) != port(n) {
        why.push("port");
    }
    if (&o.entry, &o.exit) != (&n.entry, &n.exit) {
        why.push("ends");
    }
    if (&o.kind, &o.mode, &o.transport) != (&n.kind, &n.mode, &n.transport) {
        why.push("transport");
    }
    if (&o.tcp, &o.udp, &o.target) != (&n.tcp, &n.udp, &n.target)
        || awg(o, &carried) != awg(n, &carried)
    {
        why.push("carries");
    }
    if rest(o) != rest(n) {
        why.push("config");
    }
    if o.name != n.name {
        why.push("name");
    }
    if why.is_empty() {
        return None;
    }
    let mut v = json!({ "name": n.name, "why": why });
    if port(o) != port(n) {
        v["from"] = json!(port(o));
        v["to"] = json!(port(n));
    }
    Some(v)
}

/// Notes what happened to tunnel `id` between the copy `before` and the one read now, on the servers it had and has
/// (one that stops answering right after shows it as the cause). `auto`: the panel did it by itself
pub fn note(app: &App, before: &Snapshot, id: &str, auto: bool) {
    let after = super::snapshot();
    let find = |s: &Snapshot| s.tunnels.iter().find(|t| t.id == id).cloned();
    let (old, new) = (find(before), find(&after));
    let Some(mut about) = change_of(old.as_ref(), new.as_ref()) else {
        return;
    };
    if auto {
        about["auto"] = json!(true);
    }
    let mut on: Vec<&String> = [&old, &new]
        .into_iter()
        .flatten()
        .flat_map(|t| [&t.entry, &t.exit])
        .collect();
    on.sort();
    on.dedup();
    for sid in on {
        crate::events::acted_about(app, sid, "tunnel", about.clone());
    }
}
