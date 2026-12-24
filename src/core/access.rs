//! Who may run and who may use which core.
//!
//! A server has a role: `gaming` servers run only the gaming cores (WireGuard, AmneziaWG, Kanki DNS),
//! `antifilter` servers only the anti-filter cores (Xray, Hysteria2), `panel` (the panel's own machine) and `iran`
//! (an Iran entry that only carries tunnels) run no VPN core and get no VPN user, `hybrid` servers (every server
//! made before roles existed) run everything. A core the role does not allow counts as switched off on that server,
//! whatever its own switch says, so changing the role takes effect on the next sync and switching back to `hybrid`
//! restores what the admin had chosen. An antifilter server that ran AmneziaWG before 3.70 keeps it
//! (`antifilter_awg_keep`, set once by the migration) so nobody on it is cut off.
//!
//! A user has one of three nested tiers (3.78), one account and one subscription code whatever the tier:
//! `basic` «🛡️ BASIC» (Xray + Hysteria2: the V2Ray link only), `pro` «⚡ PRO» (BASIC + AmneziaWG + WireGuard: the
//! AmneziaVPN backup, the WireGuard files and the V2Ray link), `vip` «👑 VIP» (every core: PRO + Kanki DNS
//! and the Kanki app). An account only ever has the protocols of its tier (`Tier::clamp`); an upgrade goes strictly up
//! (basic → pro / vip, pro → vip) on the same account. The names before 3.78 still read: `v2ray` is basic,
//! `gaming` / `game` is pro, `combo` is vip.
use crate::App;

/// The cores a user of each tier gets
pub const BASIC_PROTOS: &[&str] = &["xray", "hy2"];
pub const PRO_PROTOS: &[&str] = &["xray", "hy2", "awg", "wg"];
/// Every user protocol, in the order a full (vip) account lists them
pub const VIP_PROTOS: &[&str] = &["xray", "hy2", "awg", "wg"];
/// 3.82: the strict tiers delivered from now on (new accounts, renewals, upgrades): PRO is AmneziaWG + WireGuard only,
/// no V2Ray. An account delivered before 3.82 (`users.strict` = 0) keeps the protocols it has until its next renewal.
pub const STRICT_PRO_PROTOS: &[&str] = &["awg", "wg"];
/// Every tier, lowest first (the order of `Tier::rank`)
pub const TIERS: &[Tier] = &[Tier::Basic, Tier::Pro, Tier::Vip];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    Basic,
    Pro,
    Vip,
}

impl Tier {
    /// The stored name; the names before 3.78 still read ("v2ray" = basic, "gaming" / "game" = pro, "combo" = vip)
    pub fn parse(s: &str) -> Option<Tier> {
        match s.trim().to_ascii_lowercase().as_str() {
            "basic" | "v2ray" => Some(Tier::Basic),
            "pro" | "gaming" | "game" => Some(Tier::Pro),
            "vip" | "combo" => Some(Tier::Vip),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Basic => "basic",
            Tier::Pro => "pro",
            Tier::Vip => "vip",
        }
    }

    /// The name customers see (3.82: what each tier really is)
    pub fn label(self) -> &'static str {
        match self {
            Tier::Basic => "V2Ray",
            Tier::Pro => "Amnezia و WireGuard",
            Tier::Vip => "Kanki VPN",
        }
    }

    /// The name with its icon («🔸 V2Ray», «🔹 Amnezia و WireGuard», «⚡ Kanki VPN»)
    pub fn badge(self) -> &'static str {
        match self {
            Tier::Basic => "🔸 V2Ray",
            Tier::Pro => "🔹 Amnezia و WireGuard",
            Tier::Vip => "⚡ Kanki VPN",
        }
    }

    /// 3.82: the protocols a strict account of this tier gets (new accounts, renewals, upgrades)
    pub fn strict_protocols(self) -> &'static [&'static str] {
        match self {
            Tier::Basic => BASIC_PROTOS,
            Tier::Pro => STRICT_PRO_PROTOS,
            Tier::Vip => VIP_PROTOS,
        }
    }

    /// `list` without what a strict account of this tier may not have (order kept, no duplicates)
    pub fn strict_clamp(self, list: &str) -> String {
        let mut out: Vec<&str> = vec![];
        for p in list.split(',').map(|x| x.trim()).filter(|x| !x.is_empty()) {
            if self.strict_protocols().contains(&p) && !out.contains(&p) {
                out.push(p);
            }
        }
        out.join(",")
    }

    /// The protocols of `list` a strict account of this tier may not have
    pub fn strict_outside(self, list: &str) -> Vec<String> {
        list.split(',')
            .map(|x| x.trim())
            .filter(|x| !x.is_empty() && !self.strict_protocols().contains(x))
            .map(|x| x.to_string())
            .collect()
    }

    /// 0 basic, 1 pro, 2 vip
    pub fn rank(self) -> u8 {
        match self {
            Tier::Basic => 0,
            Tier::Pro => 1,
            Tier::Vip => 2,
        }
    }

    /// The tier a plan of `service` sells (anything unknown is 'vip', as before 3.78)
    pub fn of_service(service: &str) -> Tier {
        Tier::parse(service).unwrap_or(Tier::Vip)
    }

    /// The plans' name of the tier (what `Db::service_protocols` takes); the same as the stored name since 3.78
    pub fn service(self) -> &'static str {
        self.as_str()
    }

    /// Every protocol this tier is entitled to
    pub fn protocols(self) -> &'static [&'static str] {
        match self {
            Tier::Basic => BASIC_PROTOS,
            Tier::Pro => PRO_PROTOS,
            Tier::Vip => VIP_PROTOS,
        }
    }

    pub fn allows(self, proto: &str) -> bool {
        self.protocols().contains(&proto)
    }

    /// `list` without what this tier is not entitled to (order kept, no duplicates)
    pub fn clamp(self, list: &str) -> String {
        let mut out: Vec<&str> = vec![];
        for p in list.split(',').map(|x| x.trim()).filter(|x| !x.is_empty()) {
            if self.allows(p) && !out.contains(&p) {
                out.push(p);
            }
        }
        out.join(",")
    }

    /// The protocols of `list` this tier is not entitled to
    pub fn outside(self, list: &str) -> Vec<String> {
        list.split(',')
            .map(|x| x.trim())
            .filter(|x| !x.is_empty() && !self.allows(x))
            .map(|x| x.to_string())
            .collect()
    }

    /// The tier after buying `other` on top of this one: the higher of the two (the tiers are nested)
    pub fn with(self, other: Tier) -> Tier {
        self.max(other)
    }

    /// Can an account of this tier be upgraded in place to `to`? Only strictly up.
    pub fn upgrades_to(self, to: Tier) -> bool {
        to.rank() > self.rank()
    }

    /// The tiers above this one (what an upgrade may reach)
    pub fn above(self) -> Vec<Tier> {
        TIERS
            .iter()
            .copied()
            .filter(|t| self.upgrades_to(*t))
            .collect()
    }
}

/// A server's tier tags (`nodes.allowed_tiers`, a comma list of `basic` / `pro` / `vip`): which tiers' accounts it
/// takes. Empty or nothing known = every tier (a row from before 3.78 keeps everyone).
pub fn parse_tiers(s: &str) -> Vec<Tier> {
    let mut v: Vec<Tier> = s.split(',').filter_map(Tier::parse).collect();
    v.sort();
    v.dedup();
    if v.is_empty() {
        TIERS.to_vec()
    } else {
        v
    }
}

/// The stored form of a tier list (sorted, no duplicates); Err for an empty list or an unknown name
pub fn tiers_str(list: &[String]) -> Result<String, String> {
    let mut v = vec![];
    for x in list {
        v.push(Tier::parse(x).ok_or_else(|| {
            format!(
                "allowed_tiers: unknown tier {:?} (basic, pro or vip)",
                x.chars().take(16).collect::<String>()
            )
        })?);
    }
    v.sort();
    v.dedup();
    if v.is_empty() {
        return Err("allowed_tiers: at least one tier".into());
    }
    Ok(v.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(","))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Gaming,
    Antifilter,
    Hybrid,
    /// the panel's own machine: no VPN core, no VPN user
    Panel,
    /// an Iran entry: carries tunnels to the servers abroad, runs no VPN core itself
    Iran,
}

/// Every core a role decides about (wg, awg, hy2 are VPN cores of the node; xray runs in the server agent)
pub const SERVER_CORES: &[&str] = &["wg", "awg", "hy2", "xray"];

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        match s.trim().to_ascii_lowercase().as_str() {
            "gaming" => Some(Role::Gaming),
            "antifilter" => Some(Role::Antifilter),
            "hybrid" => Some(Role::Hybrid),
            "panel" => Some(Role::Panel),
            "iran" => Some(Role::Iran),
            _ => None,
        }
    }

    /// The stored value; empty or unknown (a row from before roles) is `hybrid`
    pub fn of(s: &str) -> Role {
        Role::parse(s).unwrap_or(Role::Hybrid)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Role::Gaming => "gaming",
            Role::Antifilter => "antifilter",
            Role::Hybrid => "hybrid",
            Role::Panel => "panel",
            Role::Iran => "iran",
        }
    }

    pub fn allows(self, core: &str) -> bool {
        match self {
            // AmneziaWG is WireGuard with hidden packets: as good for games as WireGuard itself
            Role::Gaming => matches!(core, "wg" | "awg"),
            Role::Antifilter => matches!(core, "xray" | "hy2"),
            Role::Hybrid => true,
            Role::Panel | Role::Iran => false,
        }
    }

    /// Does a server of this role take VPN users at all?
    pub fn serves_users(self) -> bool {
        !matches!(self, Role::Panel | Role::Iran)
    }

    /// The cores of `SERVER_CORES` this role does not run
    pub fn denied(self) -> Vec<&'static str> {
        SERVER_CORES
            .iter()
            .copied()
            .filter(|c| !self.allows(c))
            .collect()
    }

    /// The text of a refused switch
    pub fn refusal(self, core: &str) -> String {
        format!(
            "this server's role is {}: it does not run {}",
            self.as_str(),
            core_name(core)
        )
    }
}

/// Antifilter servers that ran AmneziaWG before 3.70 and keep it
fn awg_kept(app: &App, nid: &str) -> bool {
    serde_json::from_str::<Vec<String>>(&app.db.get("antifilter_awg_keep"))
        .unwrap_or_default()
        .iter()
        .any(|x| x == nid)
}

/// May VPN node `nid` run `core` by its role (with the AmneziaWG kept on old antifilter servers)?
pub fn node_allows(app: &App, nid: &str, core: &str) -> bool {
    let role = node_role(app, nid);
    role.allows(core) || (role == Role::Antifilter && core == "awg" && awg_kept(app, nid))
}

/// The role a node may be set to: a node that is the panel's own machine may only be `panel` or `hybrid`
/// (a panel that is also a VPN server, as before roles); `panel` only for that node
pub fn role_fits(nid: &str, role: Role) -> Result<(), String> {
    if role == Role::Panel && nid != "local" {
        return Err("only the panel's own server (local) can have the role panel".into());
    }
    Ok(())
}

pub fn core_name(core: &str) -> &'static str {
    match core {
        "wg" => "WireGuard",
        "awg" => "AmneziaWG",
        "hy2" => "Hysteria2",
        "xray" => "Xray",
        _ => "this core",
    }
}

/// The role of VPN node `nid` (unknown node = `hybrid`)
pub fn node_role(app: &App, nid: &str) -> Role {
    app.db.node(nid).map(|n| n.role()).unwrap_or(Role::Hybrid)
}

/// The role of agent server `sid` (the Xray servers are keyed by it; "local" is the
/// panel server): the role of the VPN node on the same machine, `hybrid` while it has none
pub fn server_role(app: &App, sid: &str) -> Role {
    if sid == "local" {
        return node_role(app, "local");
    }
    crate::agents::servers(app)
        .into_iter()
        .find(|s| s.id == sid && !s.node.is_empty())
        .map(|s| node_role(app, &s.node))
        .unwrap_or(Role::Hybrid)
}

/// 4.0: Xray never runs on a server located in Iran (Iran servers carry the tunnels to Xray abroad)
pub const IRAN_NO_XRAY: &str =
    "this server is in Iran: Xray runs only on servers abroad (users reach it through the tunnel)";

/// 4.0: and no VPN core either
pub const IRAN_NO_CORES: &str =
    "this server is in Iran: it only carries tunnels, the cores run on servers abroad";

pub(crate) fn in_iran(app: &App, sid: &str) -> bool {
    sid != "local"
        && crate::agents::servers(app)
            .iter()
            .any(|s| s.id == sid && s.loc == "iran")
}

/// Why agent server `sid` may not run `core` by its role or location (None = it may)
pub fn server_refusal(app: &App, sid: &str, core: &str) -> Option<String> {
    if in_iran(app, sid) {
        return Some(
            if core == "xray" {
                IRAN_NO_XRAY
            } else {
                IRAN_NO_CORES
            }
            .to_string(),
        );
    }
    let role = server_role(app, sid);
    (!role.allows(core)).then(|| role.refusal(core))
}

/// May agent server `sid` run `core` (xray) by its role?
pub fn server_allows(app: &App, sid: &str, core: &str) -> bool {
    server_refusal(app, sid, core).is_none()
}

/// The cores of the server agent (Xray) that have their own switch on each server
pub const AGENT_CORES: &[&str] = &["xray"];

type OffMap = std::collections::HashMap<String, Vec<String>>;

/// One change of the switches at a time: two servers switched at once both stay switched (read, change, write)
fn off_edit() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// agent server id -> its agent cores switched off (their settings stay; switching back on restores them)
fn agent_off_stored(app: &App) -> Result<OffMap, String> {
    let v = app.db.get("agent_core_off");
    if v.trim().is_empty() {
        return Ok(OffMap::new());
    }
    serde_json::from_str(&v).map_err(|e| format!("agent_core_off is damaged: {}", e))
}

/// The agent cores switched off on agent server `sid`
pub fn agent_off(app: &App, sid: &str) -> Vec<String> {
    match agent_off_stored(app) {
        Ok(mut m) => m.remove(sid).unwrap_or_default(),
        Err(e) => {
            eprintln!("access: {}", e);
            vec![]
        }
    }
}

/// Switches agent core `core` (xray | dns) of agent server `sid` off, or back on. Damaged switches are not
/// written over (every server's would be lost).
pub fn set_agent_off(app: &App, sid: &str, core: &str, off: bool) -> Result<(), String> {
    if !AGENT_CORES.contains(&core) {
        return Err("core: xray".into());
    }
    let _g = off_edit();
    let mut m = agent_off_stored(app)?;
    let l = m.entry(sid.to_string()).or_default();
    l.retain(|c| c != core);
    if off {
        l.push(core.to_string());
    }
    l.sort();
    if l.is_empty() {
        m.remove(sid);
    }
    let v = serde_json::to_string(&m).map_err(|e| e.to_string())?;
    app.db.set("agent_core_off", &v);
    Ok(())
}

/// The agent servers that have switches stored (damaged switches: none, they are not written over)
pub fn agent_off_ids(app: &App) -> Vec<String> {
    match agent_off_stored(app) {
        Ok(m) => m.into_keys().collect(),
        Err(e) => {
            eprintln!("access: {}", e);
            vec![]
        }
    }
}

/// A removed server's switches go with it
pub fn forget_agent(app: &App, sid: &str) {
    let _g = off_edit();
    let mut m = match agent_off_stored(app) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("access: the switches of {} not forgotten: {}", sid, e);
            return;
        }
    };
    if m.remove(sid).is_some() {
        match serde_json::to_string(&m) {
            Ok(v) => app.db.set("agent_core_off", &v),
            Err(e) => eprintln!("access: the switches of {} not forgotten: {}", sid, e),
        }
    }
}

/// Does agent server `sid` run `core` (xray / dns): its role allows it and its switch is on?
pub fn server_runs(app: &App, sid: &str, core: &str) -> bool {
    server_allows(app, sid, core) && !agent_off(app, sid).iter().any(|c| c == core)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 4.0: a server located in Iran runs no core at all, even with no VPN node of its own (it was `hybrid` before)
    #[test]
    fn an_iran_server_never_runs_a_core() {
        let app = crate::test_app();
        crate::agents::save_servers(
            &app,
            &[
                crate::agents::TServer {
                    id: "ir1".into(),
                    loc: "iran".into(),
                    ..Default::default()
                },
                crate::agents::TServer {
                    id: "de1".into(),
                    loc: "abroad".into(),
                    ..Default::default()
                },
            ],
        );
        assert!(!server_runs(&app, "ir1", "xray"));
        assert_eq!(
            server_refusal(&app, "ir1", "xray").as_deref(),
            Some(IRAN_NO_XRAY)
        );
        for c in ["wg", "awg", "hy2"] {
            assert_eq!(
                server_refusal(&app, "ir1", c).as_deref(),
                Some(IRAN_NO_CORES)
            );
        }
        assert!(server_runs(&app, "de1", "xray") && server_allows(&app, "de1", "wg"));
    }

    /// servers switched at the same time all keep their switch; damaged switches are never written over
    #[test]
    fn agent_switches_are_changed_one_at_a_time() {
        let app = crate::test_app();
        std::thread::scope(|sc| {
            for i in 0..16 {
                let app = &app;
                sc.spawn(move || {
                    set_agent_off(app, &format!("s{}", i), "xray", i % 2 == 0).unwrap()
                });
            }
        });
        for i in 0..16 {
            assert_eq!(
                agent_off(&app, &format!("s{}", i)),
                if i % 2 == 0 {
                    vec!["xray".to_string()]
                } else {
                    vec![]
                },
                "s{}",
                i
            );
        }
        forget_agent(&app, "s3");
        assert!(
            agent_off(&app, "s3").is_empty() && agent_off(&app, "s4") == vec!["xray".to_string()]
        );
        assert!(
            set_agent_off(&app, "s4", "dns", true).is_err(),
            "Kanki DNS is no agent core any more"
        );
        app.db.set("agent_core_off", "{not json");
        assert!(set_agent_off(&app, "s1", "xray", false).is_err());
        forget_agent(&app, "s1");
        assert_eq!(app.db.get("agent_core_off"), "{not json");
    }

    #[test]
    fn roles_split_the_cores_and_hybrid_keeps_everything() {
        for c in ["wg", "awg"] {
            assert!(
                Role::Gaming.allows(c) && !Role::Antifilter.allows(c),
                "{}",
                c
            );
        }
        for c in ["xray", "hy2"] {
            assert!(
                Role::Antifilter.allows(c) && !Role::Gaming.allows(c),
                "{}",
                c
            );
        }
        assert!(SERVER_CORES.iter().all(|c| Role::Hybrid.allows(c)));
        assert!(Role::Hybrid.denied().is_empty());
        assert_eq!(Role::Gaming.denied(), vec!["hy2", "xray"]);
        assert_eq!(Role::Antifilter.denied(), vec!["wg", "awg"]);
        // the panel and an Iran entry run no VPN core and carry no user
        for r in [Role::Panel, Role::Iran] {
            assert_eq!(r.denied().len(), SERVER_CORES.len());
            assert!(!r.serves_users());
        }
        assert!(
            Role::Gaming.serves_users()
                && Role::Antifilter.serves_users()
                && Role::Hybrid.serves_users()
        );
        assert!(
            role_fits("local", Role::Panel).is_ok()
                && role_fits("n2", Role::Panel).is_err()
                && role_fits("n2", Role::Iran).is_ok()
        );
        // a row from before roles, or a value nobody knows, is hybrid; never a role that takes cores away
        assert_eq!(Role::of(""), Role::Hybrid);
        assert_eq!(Role::of("GAMING "), Role::Gaming);
        assert_eq!(Role::of("gaming;drop table nodes"), Role::Hybrid);
        assert!(Role::parse("nonsense").is_none());
    }

    #[test]
    fn three_tiers_are_nested_and_go_only_up() {
        assert_eq!(Tier::Basic.protocols(), &["xray", "hy2"]);
        for p in ["wg", "awg"] {
            assert!(
                !Tier::Basic.allows(p) && Tier::Pro.allows(p) && Tier::Vip.allows(p),
                "{}",
                p
            );
        }
        assert!(
            !Tier::Vip.allows("dns"),
            "Kanki DNS is gone from every tier"
        );
        for p in ["xray", "hy2"] {
            assert!(TIERS.iter().all(|t| t.allows(p)), "{}", p);
        }
        assert!(!Tier::Vip.allows("ovpn") && !Tier::Vip.allows(""));
        assert_eq!(Tier::Basic.clamp("wg,xray,awg,hy2,xray"), "xray,hy2");
        assert_eq!(Tier::Pro.clamp("xray,wg,dns,hy2,awg"), "xray,wg,hy2,awg");
        assert_eq!(Tier::Pro.outside("xray,wg,dns"), vec!["dns".to_string()]);
        assert_eq!(Tier::Basic.with(Tier::Pro), Tier::Pro);
        assert_eq!(Tier::Vip.with(Tier::Basic), Tier::Vip);
        // the names before 3.78 still read
        assert_eq!(Tier::parse("v2ray"), Some(Tier::Basic));
        assert_eq!(Tier::parse("gaming"), Some(Tier::Pro));
        assert_eq!(Tier::parse("game"), Some(Tier::Pro));
        assert_eq!(Tier::parse("combo"), Some(Tier::Vip));
        assert_eq!(Tier::parse(" PRO "), Some(Tier::Pro));
        assert_eq!(Tier::parse("pro;drop"), None);
        assert_eq!(Tier::of_service(""), Tier::Vip);
        // strictly up only
        assert!(
            Tier::Basic.upgrades_to(Tier::Pro)
                && Tier::Basic.upgrades_to(Tier::Vip)
                && Tier::Pro.upgrades_to(Tier::Vip)
        );
        assert!(
            !Tier::Vip.upgrades_to(Tier::Vip)
                && !Tier::Pro.upgrades_to(Tier::Basic)
                && !Tier::Pro.upgrades_to(Tier::Pro)
        );
        assert_eq!(Tier::Basic.above(), vec![Tier::Pro, Tier::Vip]);
        assert!(Tier::Vip.above().is_empty());
        // server tags
        assert_eq!(parse_tiers(""), TIERS.to_vec());
        assert_eq!(parse_tiers("vip"), vec![Tier::Vip]);
        assert_eq!(parse_tiers("vip,basic,vip"), vec![Tier::Basic, Tier::Vip]);
        assert_eq!(
            tiers_str(&["vip".into(), "pro".into()]).as_deref(),
            Ok("pro,vip")
        );
        assert!(tiers_str(&[]).is_err() && tiers_str(&["gold".into()]).is_err());
    }
}
