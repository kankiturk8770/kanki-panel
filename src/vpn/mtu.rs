//! Safe MTU of every user config, worked out from the cores and the tunnels on the way.
//!
//! A user's packet crosses two legs:
//!
//! ```text
//!  phone ──(mobile network, ~1420-1440)──> Iran entry ──(tunnel)──> server abroad
//!  phone ──(mobile network)──────────────────────────────────────> server abroad   (direct)
//! ```
//!
//! **Leg 1** (the mobile network) is the tight one: the whole outer IPv4 packet of the core
//! (IPv4 20 + UDP 8 + the core's own header + the inner packet) must stay under `budget`
//! (setting `mtu_budget`, 1380 by default: well under what Iran's mobile networks pass, so no
//! router there ever cuts it). So the MTU of the config = `budget - overhead(core)`.
//!
//! **Leg 2** (kanki-tunnel): a Kanki link carries the user's datagrams as bytes of its own and NAT adds nothing to
//! them: no limit there. An AmneziaWG or a GRE link is an interface with an MTU of its own, and a bigger packet is cut in
//! two there or lost, so a config that goes through one fits it as well (4.5, `tunnelapi::narrowest`).
//!
//! Applied (setting `mtu_auto`, on by default; off = the hand-set `mtu` as before):
//! * WireGuard / AmneziaWG configs and links (`api::wg_uri`, the config file, the Amnezia backup);
//! * the servers' own interfaces (`wg0`, `awg0`) on every sync, so the server → phone
//!   direction is just as small (a bigger packet from the internet is cut *inside* the tunnel and
//!   each piece travels in a packet of its own; the mobile network never sees a fragment). Neither goes below 1280:
//!   through a tunnel too narrow for that, TCP is fitted to what crosses it whole (4.6.8, `Plan::tcp`).
//!
//! Nothing is stored per user: the MTU is worked out when a config is made, so a tunnel that goes
//! from FakeTCP to an AmneziaWG link (or back) changes every config on the next subscription
//! refresh and every server on the next sync, by itself.
//!
//! Not set here: Hysteria2 (QUIC sets "don't fragment" and sizes its own packets) and Xray (TCP, the kernel sizes it;
//! an mKCP inbound never goes over 1352, see `xray::panel::stream`, and the report says when that does not fit).
//!
//! Older configs (MTU 1380 or 1420) keep working: a server takes in packets bigger than its
//! interface MTU, and TCP through `wg0` / `awg0` is clamped to it both ways (`mss_rules`).
use crate::db::Node;
use crate::App;
use serde_json::{json, Value};
use std::collections::HashMap;

pub const IPV4: u16 = 20;
pub const UDP: u16 = 8;
/// WireGuard data packet: type + reserved 4, receiver 4, counter 8, Poly1305 tag 16
pub const WG: u16 = 32;
/// Hysteria2's Salamander mask: 8 bytes of salt
pub const SALAMANDER: u16 = 8;
/// below this an interface loses IPv6 (RFC 8200), so a config never goes lower
pub const MIN: u16 = 1280;
/// ... TCP is fitted to less where a tunnel needs it, down to what every IPv4 host takes
const TCP_MIN: u16 = 576;
/// No interface is given more
const MAX: u16 = 1500;
pub const DEFAULT_BUDGET: u16 = 1380;
/// The cores whose configs carry an MTU the panel sets
pub const CORES: [&str; 2] = ["wg", "awg"];

/// Automatic MTU on (the default)
pub fn auto(app: &App) -> bool {
    app.db.get("mtu_auto") != "0"
}

/// The largest outer IPv4 packet allowed on the mobile network
pub fn budget(app: &App) -> u16 {
    app.db
        .get("mtu_budget")
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|b| (1300..=1500).contains(b))
        .unwrap_or(DEFAULT_BUDGET)
}

/// The highest number of one of server `n`'s AmneziaWG values ("16", "0-64"), 0 when it is not set
fn awg_most(n: &Node, key: &str) -> u16 {
    let info = crate::api::node_info(n);
    let v = info["awg"]
        .as_array()
        .and_then(|a| a.iter().find(|kv| kv[0].as_str() == Some(key)))
        .and_then(|kv| kv[1].as_str());
    v.and_then(|v| v.rsplit('-').next()?.trim().parse().ok())
        .unwrap_or(0)
}

/// AmneziaWG 2: junk bytes in front of every data packet (`S4`, 0 when not set)
pub fn awg_pad(n: &Node) -> u16 {
    awg_most(n, "S4").min(256)
}

/// Bytes a core puts around one inner packet on the mobile network, outer IPv4 + UDP included
pub fn overhead(core: &str, awg_pad: u16) -> Option<u16> {
    match core {
        "wg" => Some(IPV4 + UDP + WG),
        "awg" => Some(IPV4 + UDP + WG + awg_pad),
        _ => None,
    }
}

/// The MTU of a config for a path that takes outer packets up to `cap` bytes, and whether it really
/// fits (false = the path is so small that even the 1280 floor is cut: fix the tunnel)
pub fn safe(cap: u16, overhead: u16) -> (u16, bool) {
    let m = cap.saturating_sub(overhead);
    (m.clamp(MIN, MAX), m >= MIN)
}

/// The MTU of a config that names none: what the panel's defaults make of it
pub fn by_default(awg_pad: u16) -> u16 {
    safe(DEFAULT_BUDGET, (IPV4 + UDP + WG).saturating_add(awg_pad)).0
}

// ------------------------------------------------------------------ the tunnels on the way

/// What one config of one core on one server gets
#[derive(Clone, Debug)]
pub struct Plan {
    pub core: String,
    /// through an Iran tunnel (false = straight to the server)
    pub via: bool,
    pub cap: u16,
    /// the tunnel that sets `cap` ("" = the mobile network does)
    pub limit: String,
    pub overhead: u16,
    /// what AmneziaWG 3.1 adds to a packet at random at most, never past the largest one its connection has seen
    random: u16,
    pub mtu: u16,
    pub fits: bool,
}

impl Plan {
    /// The largest TCP packet that crosses the path in one piece, also where a config cannot be as small as that. There
    /// the random bytes count too: another packet as large as the config lets them go past the path
    fn tcp(&self) -> u16 {
        let whole = self.cap.saturating_sub(self.overhead);
        if whole >= MIN {
            whole.min(MAX)
        } else {
            whole.saturating_sub(self.random).max(TCP_MIN)
        }
    }

    pub fn json(&self) -> Value {
        json!({ "core": self.core, "via": if self.via { "tunnel" } else { "direct" }, "cap": self.cap, "limit": self.limit, "overhead": self.overhead, "mtu": self.mtu, "wire": self.mtu.saturating_add(self.overhead), "fits": self.fits })
    }
}

/// The largest outer packet that reaches UDP `port` of server `sid` whole, and the tunnel that sets it ("" = the mobile
/// network does)
fn cap_of(app: &App, sid: &str, port: Option<u16>) -> (u16, String) {
    let budget = budget(app);
    port.and_then(|p| crate::tunnelapi::narrowest(sid, p, false))
        .filter(|(mtu, _)| *mtu < budget)
        .unwrap_or((budget, String::new()))
}

/// The plan of a core's config on a server, `via` = the copy through the server's Iran tunnel
pub fn plan(app: &App, n: &Node, core: &str, via: bool) -> Option<Plan> {
    let (pad, random) = if core == "awg" {
        (awg_pad(n), awg_most(n, "ContentPaddingAddition"))
    } else {
        (0, 0)
    };
    let oh = overhead(core, pad)?;
    // the main configs of a server whose address is an Iran entry go through the tunnel too
    let via = via || crate::direct::through_tunnel(app, n);
    let (cap, limit) = if via {
        let sid = crate::twin::sid_of_node(app, &n.id);
        cap_of(app, &sid, crate::twin::core_port(n, core))
    } else {
        (budget(app), String::new())
    };
    let (mtu, fits) = safe(cap, oh);
    Some(Plan {
        core: core.into(),
        via,
        cap,
        limit,
        overhead: oh,
        random,
        mtu,
        fits,
    })
}

/// Does `core` run on server `n` (it has its port)?
fn runs(n: &Node, core: &str) -> bool {
    let info = crate::api::node_info(n);
    let key = match core {
        "wg" => "wg_port",
        "awg" => "awg_port",
        _ => return false,
    };
    info[key]
        .as_str()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .or_else(|| info[key].as_u64().and_then(|p| u16::try_from(p).ok()))
        .is_some_and(|p| p > 0)
}

/// The hand-set MTU (automatic MTU off)
fn manual(app: &App, _core: &str) -> u16 {
    app.db
        .get("mtu")
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|m| (576..=9000).contains(m))
        .unwrap_or(1380)
}

/// The MTU a config of `core` on server `n` gets (`via`: the copy through its Iran tunnel)
pub fn client(app: &App, n: &Node, core: &str, via: bool) -> u16 {
    if !auto(app) {
        return manual(app, core);
    }
    plan(app, n, core, via)
        .map(|p| p.mtu)
        .unwrap_or_else(|| manual(app, core))
}

/// The MTU of a core's own interface on server `n`: what crosses each of its paths (direct and through
/// the tunnel) whole, so what the server sends back fits the phone's path too. Below `MIN` it is TCP's alone
/// (`apply_ifaces`). None = automatic MTU off.
pub fn server(app: &App, n: &Node, core: &str) -> Option<u16> {
    if !auto(app) {
        return None;
    }
    let direct = plan(app, n, core, false)?.tcp();
    let via = crate::twin::of_node_core(app, n, core).and_then(|_| plan(app, n, core, true));
    Some(via.map_or(direct, |v| v.tcp().min(direct)))
}

/// interface -> MTU for the sync of server `n`. Automatic MTU off: every interface with 0, which
/// takes our TCP MSS rules away and leaves the MTU as it is.
pub fn ifaces(app: &App, n: &Node) -> HashMap<String, u16> {
    let mut m = HashMap::new();
    for (core, iface) in [("wg", "wg0"), ("awg", "awg0")] {
        m.insert(iface.to_string(), server(app, n, core).unwrap_or(0));
    }
    m
}

/// The interfaces `apply_ifaces` may touch
const IFACES: [&str; 2] = ["wg0", "awg0"];
/// comment on our TCP MSS rules, so only ours are ever removed
const MSS_TAG: &str = "kanki-mtu";

/// The TCP MSS rules of an interface (`tool` = iptables / ip6tables): every TCP connection through it
/// is made with segments that fit its MTU, both ways. So an older config with a bigger MTU (1380,
/// 1420) still gets every download in whole packets, without waiting for "packet too big" answers that
/// some sites never send.
fn mss_rules(tool: &str, iface: &str, mtu: u16) -> Vec<Vec<String>> {
    let mss = mtu
        .saturating_sub(if tool == "ip6tables" { 60 } else { 40 })
        .to_string();
    let tag = format!("{}-{}", MSS_TAG, iface);
    ["-i", "-o"]
        .iter()
        .map(|dir| {
            [
                tool,
                "-w",
                "-t",
                "mangle",
                "-A",
                "FORWARD",
                dir,
                iface,
                "-p",
                "tcp",
                "--tcp-flags",
                "SYN,RST",
                "SYN",
                "-m",
                "comment",
                "--comment",
                &tag,
                "-j",
                "TCPMSS",
                "--set-mss",
                &mss,
            ]
            .iter()
            .map(|x| x.to_string())
            .collect()
        })
        .collect()
}

/// Every TCP MSS rule of `iface` is in place (iptables -C; ip6tables only where it exists)
fn mss_present(iface: &str, mtu: u16) -> bool {
    ["iptables", "ip6tables"].iter().all(|tool| {
        let here = std::process::Command::new(tool)
            .arg("-V")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        !here
            || mss_rules(tool, iface, mtu).iter().all(|r| {
                let mut c = r.clone();
                if let Some(a) = c.iter_mut().find(|x| *x == "-A") {
                    *a = "-C".into();
                }
                run_quiet(&c)
            })
    })
}

fn run_quiet(args: &[String]) -> bool {
    std::process::Command::new(&args[0])
        .args(&args[1..])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Removes every rule of ours for `iface` from the mangle FORWARD chain of `tool` (false = one may be left)
fn mss_clear(tool: &str, iface: &str) -> bool {
    let out = match std::process::Command::new(tool)
        .args(["-w", "-t", "mangle", "-S", "FORWARD"])
        .output()
    {
        Ok(o) if o.status.success() => o,
        Ok(_) => return false,
        Err(e) => {
            eprintln!("mtu: {}: {}", tool, e);
            return false;
        }
    };
    mss_deletes(tool, iface, &String::from_utf8_lossy(&out.stdout))
        .iter()
        .all(|a| run_quiet(a))
}

/// The commands that delete our rules for `iface` from `-S FORWARD` lines: only whole rules with our own comment
/// ("-A FORWARD ... --comment kanki-mtu-wg0 ...")
fn mss_deletes(tool: &str, iface: &str, listed: &str) -> Vec<Vec<String>> {
    let tag = format!("{}-{}", MSS_TAG, iface);
    listed
        .lines()
        .filter(|line| {
            line.starts_with("-A FORWARD ")
                && line.split_whitespace().any(|w| w.trim_matches('"') == tag)
        })
        .map(|line| {
            let mut a: Vec<String> = vec![
                tool.into(),
                "-w".into(),
                "-t".into(),
                "mangle".into(),
                "-D".into(),
            ];
            a.extend(
                line.split_whitespace()
                    .skip(1)
                    .map(|w| w.trim_matches('"').to_string()),
            );
            a
        })
        .collect()
}

/// What the agent did last (interface -> MTU): the rules are rewritten only when it changes
fn applied() -> &'static std::sync::Mutex<HashMap<String, u16>> {
    static M: std::sync::OnceLock<std::sync::Mutex<HashMap<String, u16>>> =
        std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

/// On a server: give `wg0` / `awg0` the MTU the panel worked out (only when it differs, only
/// interfaces that exist; a restart of wg-quick puts its own value back until the next sync), and
/// clamp TCP to it on `wg0` and `awg0`. 0 = automatic MTU off: our rules go, the MTU stays.
/// 4.6.8: less than `MIN` is for TCP alone. The interface keeps `MIN`: a packet that may not be cut (QUIC, a video call) and
/// is as large as a config allows would not get into a smaller one at all.
pub fn apply_ifaces(want: &HashMap<String, u16>) {
    apply_ifaces_with(want, mss_present, set_mss);
}

/// `apply_ifaces` with the checks and the rule writer given. 3.85: the rules are rewritten by one call at a time,
/// the record of what was done is held only to read or change it (never while a tool runs), and a value counts as
/// done only once its rules really went in (a failed round was never tried again).
fn apply_ifaces_with(
    want: &HashMap<String, u16>,
    present: impl Fn(&str, u16) -> bool,
    set: impl Fn(&str, u16) -> bool,
) {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for (iface, mtu) in want {
        let mtu = *mtu;
        if !IFACES.contains(&iface.as_str()) || (mtu != 0 && !(TCP_MIN..=MAX).contains(&mtu)) {
            continue;
        }
        if mtu != 0 {
            let own = mtu.max(MIN);
            if let Ok(cur) = std::fs::read_to_string(format!("/sys/class/net/{}/mtu", iface)) {
                if cur.trim().parse::<u16>().ok() != Some(own) {
                    let ok = std::process::Command::new("ip")
                        .args(["link", "set", "dev", iface, "mtu", &own.to_string()])
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false);
                    if !ok {
                        eprintln!("mtu: could not set {} to {}", iface, own);
                    }
                }
            }
        }
        let same = applied()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(iface)
            == Some(&mtu);
        // 3.68: the same MTU is skipped only while our rules are still there (a ufw reload or `iptables -F`
        // drops them: they are put back on the next sync instead of never)
        if same && (mtu == 0 || present(iface, mtu)) {
            continue;
        }
        let ok = set(iface, mtu);
        let mut done = applied().lock().unwrap_or_else(|e| e.into_inner());
        if ok {
            done.insert(iface.clone(), mtu);
        } else {
            done.remove(iface);
        }
    }
}

/// Our TCP MSS rules of `iface` replaced by those of `mtu` (0 = none). False when iptables did not take them
/// (ip6tables is best effort: a server without IPv6 filtering refuses it every time).
fn set_mss(iface: &str, mtu: u16) -> bool {
    let mut ok = true;
    for tool in ["iptables", "ip6tables"] {
        if !crate::isolate::tool_here(tool) {
            continue;
        }
        let mut done = mss_clear(tool, iface);
        if mtu != 0 {
            done &= mss_rules(tool, iface, mtu).iter().all(|r| run_quiet(r));
        }
        if !done && tool == "iptables" {
            eprintln!(
                "mtu: the TCP MSS rules of {} were not set (tried again on the next sync)",
                iface
            );
            ok = false;
        }
    }
    ok
}

/// Our TCP MSS rules go from this server (its VPN part was removed). Blocking.
pub fn clear() -> Result<(), String> {
    match IFACES.iter().filter(|i| !set_mss(i, 0)).count() {
        0 => Ok(()),
        n => Err(format!("the TCP MSS rules of {} interfaces stayed", n)),
    }
}

// ------------------------------------------------------------------ the panel's report

/// Bytes each layer adds (for the report): (name, bytes, what it is)
pub fn layers() -> Value {
    json!([
        { "name": "IPv4", "bytes": IPV4, "kind": "base" },
        { "name": "UDP", "bytes": UDP, "kind": "base" },
        { "name": "WireGuard", "bytes": WG, "kind": "core" },
        { "name": "AmneziaWG", "bytes": WG, "plus": "S4", "kind": "core" },
        { "name": "Hysteria2 (Salamander)", "bytes": SALAMANDER, "plus": "QUIC", "kind": "core" },
    ])
}

/// Everything the panel would give: per server, per core, direct and through the tunnel
pub fn report(app: &App) -> Value {
    let mut rows = vec![];
    for n in app.db.nodes() {
        for core in CORES {
            let Some(d) = plan(app, &n, core, false) else {
                continue;
            };
            if !runs(&n, core) {
                continue;
            }
            let mut r = d.json();
            r["node"] = json!(n.name);
            r["node_id"] = json!(n.id);
            rows.push(r);
            if crate::twin::of_node_core(app, &n, core).is_some() && !d.via {
                if let Some(v) = plan(app, &n, core, true) {
                    let mut r = v.json();
                    r["node"] = json!(n.name);
                    r["node_id"] = json!(n.id);
                    rows.push(r);
                }
            }
        }
    }
    // Xray mKCP inbounds: their own packet size is set on the inbound; only checked here
    let b = budget(app);
    let xray: Vec<Value> = crate::xray::panel::settings(app)
        .inbounds
        .iter()
        .filter(|ib| ib.enabled && ib.network == "kcp")
        .map(|ib| {
            // the config of the inbound never goes over 1352 (`xray::panel::stream`); 0 = Xray's own 1350
            let m = if ib.kcp_mtu == 0 { 1350 } else { ib.kcp_mtu.min(1352) };
            let wire = m + u32::from(IPV4 + UDP);
            let (cap, limit) = cap_of(app, &ib.server, Some(ib.port));
            json!({ "id": ib.id, "mtu": m, "wire": wire, "cap": cap, "limit": limit, "fits": wire <= u32::from(cap) })
        })
        .collect();
    json!({ "auto": auto(app), "budget": b, "manual": manual(app, "wg"), "layers": layers(), "rows": rows, "xray_kcp": xray })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_of_each_core() {
        assert_eq!(overhead("wg", 0), Some(60));
        assert_eq!(overhead("awg", 0), Some(60));
        assert_eq!(overhead("awg", 16), Some(76));
        assert_eq!(overhead("hy2", 0), None);
        // 1380 on the mobile network: WireGuard 1320
        assert_eq!(safe(1380, 60), (1320, true));
        // a path too small for 1280 keeps 1280 and says it does not fit
        assert_eq!(safe(1280, 60), (1280, false));
    }

    /// Straight to the server the mobile network is the limit; through an AmneziaWG link the link is, and the server's
    /// own interface follows it. A tunnel without an interface changes nothing.
    #[test]
    fn a_config_through_an_amneziawg_link_fits_the_link() {
        let app = crate::test_app();
        let info = json!({ "wg_port": "51820", "wg_pub": "k", "awg_port": "51821", "awg_pub": "k",
            "awg": [["S4", "16"]] });
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online) VALUES('n1','DE','https://5.5.5.1:2096','5.5.5.1','tok','custom',?1,1)", &[&info.to_string()]).unwrap();
        let machine = |id: &str, node: &str, addr: &str| crate::agents::TServer {
            id: id.into(),
            name: id.into(),
            node: node.into(),
            addr: addr.into(),
            ..Default::default()
        };
        crate::agents::save_servers(
            &app,
            &[
                machine("ir", "", "203.0.113.5"),
                machine("de", "n1", "5.5.5.1"),
            ],
        );
        let tunnel = |awg: Option<Value>| {
            crate::tunnelapi::test_set(vec![crate::tunnelapi::Tunnel {
                id: "a".into(),
                name: "IR-DE".into(),
                entry: "ir".into(),
                exit: "de".into(),
                enabled: true,
                awg,
                carries: crate::tunnelapi::Carries {
                    tcp: vec![],
                    udp: vec![(4000, 51820), (4001, 51821)],
                },
                ..Default::default()
            }])
        };
        let n = app.db.node("n1").unwrap();
        let mtus = |core: &str| {
            (
                client(&app, &n, core, false),
                client(&app, &n, core, true),
                server(&app, &n, core).unwrap(),
            )
        };
        tunnel(None);
        assert_eq!(mtus("wg"), (1320, 1320, 1320));
        tunnel(Some(json!({ "mtu": 0, "wrap": false })));
        assert_eq!(mtus("wg"), (1320, 1300, 1300));
        assert_eq!(mtus("awg"), (1304, 1284, 1284));
        let row = |via: &str| {
            let r = report(&app);
            let rows = r["rows"].as_array().unwrap();
            let x = rows.iter().find(|x| x["core"] == "wg" && x["via"] == via);
            let x = x.unwrap();
            (
                x["fits"].as_bool().unwrap(),
                x["limit"].as_str().unwrap().to_string(),
            )
        };
        // inside a Kanki link, before its ends said anything: no limit, the mobile network sets the size
        tunnel(Some(json!({ "mtu": 0, "wrap": true })));
        assert_eq!(mtus("wg"), (1320, 1320, 1320));
        assert_eq!(mtus("awg"), (1304, 1304, 1304));
        assert_eq!(row("tunnel"), (true, String::new()));
        // a link too narrow for any config: the lowest MTU, and the report names the tunnel
        tunnel(Some(json!({ "mtu": 1280, "wrap": false })));
        assert_eq!(mtus("wg"), (1320, 1280, 1220));
        assert_eq!(row("direct"), (true, String::new()));
        assert_eq!(row("tunnel"), (false, "IR-DE".to_string()));
        // 4.6.8: values that leave a config of 1280 no room in a link of the default size cut every full packet in two:
        // TCP is fitted to it, with room for the bytes AmneziaWG adds at random
        tunnel(Some(json!({ "mtu": 0, "wrap": false })));
        for (s4, sent) in [("20", 1280), ("21", 1215), ("24", 1212)] {
            let awg = json!([["S4", s4], ["ContentPaddingAddition", "0-64"]]);
            let info = json!({ "awg_port": "51821", "awg_pub": "k", "awg": awg }).to_string();
            app.db
                .exec("UPDATE nodes SET info=?1 WHERE id='n1'", &[&info])
                .unwrap();
            let n = app.db.node("n1").unwrap();
            let got = (client(&app, &n, "awg", true), server(&app, &n, "awg"));
            assert_eq!(got, (1280, Some(sent)), "S4 = {}", s4);
        }
    }

    #[test]
    fn a_server_takes_a_size_that_is_for_tcp_alone() {
        let taken = std::cell::Cell::new(0);
        apply_ifaces_with(
            &HashMap::from([("wg0".to_string(), 1212u16)]),
            |_, _| true,
            |_, m| {
                taken.set(m);
                true
            },
        );
        assert_eq!(taken.get(), 1212);
    }

    #[test]
    fn a_whole_packet_never_passes_the_budget() {
        for b in [1300u16, 1380, 1420, 1500] {
            for (core, pad) in [("wg", 0), ("awg", 0), ("awg", 32)] {
                let oh = overhead(core, pad).unwrap();
                let (m, fits) = safe(b, oh);
                if fits {
                    assert!(m + oh <= b, "{} {} {}", core, b, m);
                }
            }
        }
    }

    #[test]
    fn tcp_is_clamped_to_the_mtu_both_ways() {
        let r = mss_rules("iptables", "wg0", 1320);
        assert_eq!(r.len(), 2);
        assert!(r.iter().all(
            |x| x.ends_with(&["--set-mss".to_string(), "1280".to_string()])
                && x.contains(&"kanki-mtu-wg0".to_string())
        ));
        assert!(r[0].contains(&"-i".to_string()) && r[1].contains(&"-o".to_string()));
        assert!(mss_rules("ip6tables", "awg0", 1324)[0]
            .ends_with(&["--set-mss".to_string(), "1264".to_string()]));
    }

    #[test]
    fn a_value_counts_as_done_only_once_its_rules_went_in() {
        use std::cell::Cell;
        let iface = "awg0";
        applied()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(iface);
        let want = HashMap::from([(iface.to_string(), 1320u16), ("eth9".to_string(), 1300)]);
        let (tries, works) = (Cell::new(0), Cell::new(false));
        let set = |i: &str, m: u16| {
            assert_eq!((i, m), (iface, 1320), "only our interfaces are touched");
            tries.set(tries.get() + 1);
            works.get()
        };
        // iptables refused: tried again on the next sync, not taken as done
        apply_ifaces_with(&want, |_, _| true, set);
        apply_ifaces_with(&want, |_, _| true, set);
        assert_eq!(tries.get(), 2);
        works.set(true);
        apply_ifaces_with(&want, |_, _| true, set);
        apply_ifaces_with(&want, |_, _| true, set);
        assert_eq!(tries.get(), 3);
        // the rules went missing (a firewall reload): put back
        apply_ifaces_with(&want, |_, _| false, set);
        assert_eq!(tries.get(), 4);
        // a value outside TCP_MIN..=MAX is never applied
        apply_ifaces_with(
            &HashMap::from([(iface.to_string(), 9000u16)]),
            |_, _| true,
            set,
        );
        assert_eq!(tries.get(), 4);
    }

    #[test]
    fn only_our_own_rules_are_deleted_and_every_command_waits_for_the_lock() {
        let listed = "-P FORWARD ACCEPT\n-A FORWARD -i wg0 -p tcp -m tcp --tcp-flags SYN,RST SYN -m comment --comment \"kanki-mtu-wg0\" -j TCPMSS --set-mss 1280\n-A FORWARD -i wg0 -p tcp -m comment --comment \"kanki-mtu-wg0x\" -j ACCEPT\n-A FORWARD -i awg0 -m comment --comment kanki-mtu-awg0 -j TCPMSS --set-mss 1280\n";
        let d = mss_deletes("iptables", "wg0", listed);
        assert_eq!(d.len(), 1);
        assert_eq!(
            &d[0][..6],
            &["iptables", "-w", "-t", "mangle", "-D", "FORWARD"].map(String::from)
        );
        assert!(d[0].contains(&"kanki-mtu-wg0".to_string()));
        assert!(mss_rules("iptables", "wg0", 1320)
            .iter()
            .all(|r| r[1] == "-w"));
    }

    /// On a real machine, in a network namespace with an interface wg0 (root; `scripts/kernel_tests.sh`)
    #[test]
    #[ignore]
    fn mtu_live() {
        let rules = || {
            String::from_utf8_lossy(
                &std::process::Command::new("iptables")
                    .args(["-t", "mangle", "-S", "FORWARD"])
                    .output()
                    .unwrap()
                    .stdout,
            )
            .to_string()
        };
        apply_ifaces(&HashMap::from([
            ("wg0".to_string(), 1320),
            ("eth0".to_string(), 1300),
        ]));
        assert_eq!(
            std::fs::read_to_string("/sys/class/net/wg0/mtu")
                .unwrap()
                .trim(),
            "1320"
        );
        let r = rules();
        assert_eq!(r.matches("kanki-mtu-wg0").count(), 2, "{}", r);
        assert_eq!(r.matches("--set-mss 1280").count(), 2);
        assert!(!r.contains("eth0"));
        // a new value replaces the rules, no second copy
        apply_ifaces(&HashMap::from([("wg0".to_string(), 1300)]));
        let r = rules();
        assert_eq!(r.matches("kanki-mtu-wg0").count(), 2, "{}", r);
        assert!(r.contains("--set-mss 1260") && !r.contains("--set-mss 1280"));
        assert_eq!(
            std::fs::read_to_string("/sys/class/net/wg0/mtu")
                .unwrap()
                .trim(),
            "1300"
        );
        // behind a tunnel too narrow for a config of 1280: TCP follows, the interface stays at 1280
        apply_ifaces(&HashMap::from([("wg0".to_string(), 1276)]));
        assert_eq!(rules().matches("--set-mss 1236").count(), 2, "{}", rules());
        assert_eq!(
            std::fs::read_to_string("/sys/class/net/wg0/mtu")
                .unwrap()
                .trim(),
            "1280"
        );
        apply_ifaces(&HashMap::from([("wg0".to_string(), 1300)]));
        // off: the rules go, the MTU stays
        apply_ifaces(&HashMap::from([("wg0".to_string(), 0)]));
        assert!(!rules().contains("kanki-mtu"), "{}", rules());
        assert_eq!(
            std::fs::read_to_string("/sys/class/net/wg0/mtu")
                .unwrap()
                .trim(),
            "1300"
        );
        apply_ifaces(&HashMap::from([("wg0".to_string(), 1300)]));
        clear().expect("clear");
        assert!(!rules().contains("kanki-mtu"), "{}", rules());
    }
}
