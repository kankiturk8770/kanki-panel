//! An account, a server and a key as they are kept
use super::*;

#[derive(Clone, Debug, Default, Serialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub code: String,
    pub limit_gb: f64,
    pub used_bytes: i64,
    pub expires_at: i64,
    pub max_conn: i64,
    pub enabled: bool,
    pub protocols: String,
    pub nodes: String,
    pub notes: String,
    pub tg_id: i64,
    pub created_at: i64,
    pub last_seen: i64,
    pub online: i64,
    pub warned: i64,
    /// the stored tier ('basic' | 'pro' | 'vip'; a name before 3.78 still reads; empty = not set yet, see `tier()`)
    #[serde(rename = "tier_stored")]
    pub tier_raw: String,
    /// 3.69: 1 = the Xray / Hysteria2 credentials are keyed by the panel (`creds`); 0 = derived from the code as
    /// before (every account made earlier)
    #[serde(skip)]
    pub cred: i64,
    /// 3.82: true = delivered as a strict tier (V2Ray only / AmneziaWG + WireGuard only / the Kanki app only);
    /// false = an account delivered before 3.82, which keeps what it has and how it was shown until its next renewal
    pub strict: bool,
}

impl User {
    pub(super) fn from_row(r: &Row) -> rusqlite::Result<User> {
        Ok(User {
            id: r.get(0)?,
            username: r.get(1)?,
            code: r.get(2)?,
            limit_gb: r.get(3)?,
            used_bytes: r.get(4)?,
            expires_at: r.get(5)?,
            max_conn: r.get(6)?,
            enabled: r.get::<_, i64>(7)? == 1,
            protocols: r.get(8)?,
            nodes: r.get(9)?,
            notes: r.get(10)?,
            tg_id: r.get(11)?,
            created_at: r.get(12)?,
            last_seen: r.get(13)?,
            online: r.get(14)?,
            warned: r.get(15)?,
            tier_raw: r.get::<_, Option<String>>(16)?.unwrap_or_default(),
            cred: r.get::<_, Option<i64>>(17)?.unwrap_or(0),
            strict: r.get::<_, Option<i64>>(18)?.unwrap_or(1) == 1,
        })
    }

    /// The account's tier: the stored one, or (a row from before tiers, or one written without it) the
    /// tier its protocols make
    pub fn tier(&self) -> crate::access::Tier {
        crate::access::Tier::parse(&self.tier_raw)
            .unwrap_or_else(|| tier_of_protocols(&self.protocols))
    }

    /// How many devices it may have at once now, as it is counted and as its owner is told (0 = as many as come).
    /// `limit_on` = `Db::conn_limit_on`; `max_conn` is what was sold, and stays
    pub fn places(&self, limit_on: bool) -> i64 {
        if limit_on {
            self.max_conn
        } else {
            0
        }
    }

    pub fn sub_code(&self) -> String {
        format!("kanki-{}-{}", self.id, self.code)
    }

    pub fn used_gb(&self) -> f64 {
        crate::util::gb(self.used_bytes)
    }

    pub fn expired(&self) -> bool {
        self.expires_at > 0 && self.expires_at <= now()
    }

    pub fn over_quota(&self) -> bool {
        self.limit_gb > 0.0 && self.used_gb() >= self.limit_gb
    }

    /// کاربر الان اجازه‌ی اتصال دارد؟
    pub fn active(&self) -> bool {
        self.enabled && !self.expired() && !self.over_quota()
    }

    pub fn status(&self) -> &'static str {
        if !self.enabled {
            "Disabled"
        } else if self.expired() {
            "Expired"
        } else if self.over_quota() {
            "Limited"
        } else {
            "Active"
        }
    }

    pub fn has_proto(&self, p: &str) -> bool {
        self.protocols.split(',').any(|x| x.trim() == p)
    }

    /// The account's service: its stored tier ('basic', 'pro', 'vip'); an account with no readable tier is read
    /// from its protocols (`tier_of_protocols`). 4.0: never from the protocols when a tier is stored (a VIP account
    /// and a PRO account from before 3.82 have the same four cores now that Kanki DNS is gone)
    pub fn service(&self) -> &'static str {
        self.tier().as_str()
    }

    /// 3.82: what the account is shown and sent. A strict account: V2Ray (basic) · AmneziaVPN backup + WireGuard
    /// files (pro) · the Kanki app's code (vip), never another tier's. An account from before keeps exactly what
    /// 3.81 showed it (the V2Ray link for every tier, the backup and files from PRO up, the code for VIP).
    pub fn shows_v2(&self) -> bool {
        if self.combo_trial() {
            return true;
        }
        if self.strict {
            self.tier() == crate::access::Tier::Basic
        } else {
            true
        }
    }

    pub fn shows_wg(&self) -> bool {
        if self.combo_trial() {
            return true;
        }
        if self.strict {
            self.tier() == crate::access::Tier::Pro
        } else {
            self.tier() != crate::access::Tier::Basic
        }
    }

    /// 3.82: the bot's free trial: one account with both services the bot sells, V2Ray and AmneziaWG / WireGuard,
    /// so the customer tries both and buys the one that suits them (the VIP trial is the Kanki app's own)
    pub fn combo_trial(&self) -> bool {
        self.notes == "trial"
            && self.tier() != crate::access::Tier::Vip
            && (self.has_proto("xray") || self.has_proto("hy2"))
            && (self.has_proto("wg") || self.has_proto("awg"))
    }

    pub fn shows_code(&self) -> bool {
        self.tier() == crate::access::Tier::Vip
    }

    /// May this account get `proto`? A strict account only its strict tier's protocols, an older one its tier's
    pub fn fits(&self, proto: &str) -> bool {
        if self.combo_trial() {
            return crate::access::Tier::Basic
                .strict_protocols()
                .contains(&proto)
                || crate::access::Tier::Pro.strict_protocols().contains(&proto);
        }
        if self.strict {
            self.tier().strict_protocols().contains(&proto)
        } else {
            self.tier().allows(proto)
        }
    }

    pub fn explicit_nodes(&self) -> bool {
        !self.nodes.trim().is_empty()
    }

    /// Is server `n` one of this user's, for a core that runs beside its VPN part (Xray): their own list names it, or
    /// they have none and it takes their tier. (`accept_all` is about new peers of the VPN part, not about Xray)
    pub fn takes_server(&self, n: &Node) -> bool {
        if self.explicit_nodes() {
            self.nodes.split(',').any(|x| x.trim() == n.id)
        } else if self.combo_trial() {
            n.takes(crate::access::Tier::Basic) || n.takes(crate::access::Tier::Pro)
        } else {
            n.takes(self.tier())
        }
    }

    /// Users without an explicit node list land on every node that accepts them and is tagged for their tier
    /// (3.78 `allowed_tiers`); an explicit list (the admin's own choice for this account) wins over the tags
    pub fn on(&self, n: &Node) -> bool {
        if self.explicit_nodes() {
            self.nodes.split(',').any(|x| x.trim() == n.id)
        } else if self.combo_trial() {
            // the two-service trial lands on the servers of both tiers it tries
            n.accept_all
                && (n.takes(crate::access::Tier::Basic) || n.takes(crate::access::Tier::Pro))
        } else {
            n.accept_all && n.takes(self.tier())
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Node {
    pub id: String,
    pub name: String,
    pub address: String,
    pub endpoint: String,
    pub token: String,
    pub enabled: bool,
    pub online: bool,
    pub last_sync: i64,
    pub info: String,
    pub note: String,
    pub insecure: bool,
    pub drain: bool,
    pub maint: bool,
    pub accept_all: bool,
    pub endpoint_mode: String,
    pub sync_state: String,
    /// 'gaming' | 'antifilter' | 'hybrid' (see `crate::access::Role`)
    #[serde(rename = "role")]
    pub role_raw: String,
    /// 3.78: the tiers whose accounts this server takes (`basic,pro,vip`; see `crate::access::parse_tiers`)
    pub allowed_tiers: String,
}

impl Node {
    pub(super) fn from_row(r: &Row) -> rusqlite::Result<Node> {
        Ok(Node {
            id: r.get(0)?,
            name: r.get(1)?,
            address: r.get(2)?,
            endpoint: r.get(3)?,
            token: crate::secrets::opened(
                crate::secrets::NODE_TOKEN,
                &r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            ),
            enabled: r.get::<_, i64>(5)? == 1,
            online: r.get::<_, i64>(6)? == 1,
            last_sync: r.get(7)?,
            info: r.get(8)?,
            note: r.get(9)?,
            insecure: r.get::<_, i64>(10)? == 1,
            drain: r.get::<_, i64>(11)? == 1,
            maint: r.get::<_, i64>(12)? == 1,
            accept_all: r.get::<_, i64>(13)? == 1,
            endpoint_mode: r.get(14)?,
            sync_state: r.get(15)?,
            role_raw: r.get::<_, Option<String>>(16)?.unwrap_or_default(),
            allowed_tiers: r.get::<_, Option<String>>(17)?.unwrap_or_default(),
        })
    }

    /// The tiers this server takes (empty = all three)
    pub fn tiers(&self) -> Vec<crate::access::Tier> {
        crate::access::parse_tiers(&self.allowed_tiers)
    }

    /// Does this server take accounts of tier `t`?
    pub fn takes(&self, t: crate::access::Tier) -> bool {
        self.tiers().contains(&t)
    }

    pub fn role(&self) -> crate::access::Role {
        crate::access::Role::of(&self.role_raw)
    }

    /// Node takes new users and shows on the subscription page (not in maintenance). A node in maintenance is
    /// still synced, so users already on it keep working ("Under maintenance: new users are not sent here").
    pub fn usable(&self) -> bool {
        self.enabled && !self.maint
    }
}

#[derive(Clone, Debug)]
pub struct Peer {
    pub user_id: i64,
    pub node_id: String,
    pub proto: String,
    pub privkey: String,
    pub pubkey: String,
    pub psk: String,
    pub ip: String,
    pub rx: i64,
    pub tx: i64,
}

/// What a sync round needs of a peer: everything but its private key
#[derive(Clone, Debug, PartialEq)]
pub struct SyncPeer {
    pub pubkey: String,
    pub psk: String,
    pub ip: String,
    pub rx: i64,
    pub tx: i64,
}

impl From<Peer> for SyncPeer {
    fn from(p: Peer) -> SyncPeer {
        SyncPeer {
            pubkey: p.pubkey,
            psk: p.psk,
            ip: p.ip,
            rx: p.rx,
            tx: p.tx,
        }
    }
}

/// The peers of one server, by (user, protocol)
pub type NodePeers = std::collections::HashMap<(i64, String), SyncPeer>;

pub const CODE_DIGITS: usize = 39;

/// The protocol list with `p` added or removed; None when it is already that way.
pub(crate) fn toggle_proto(list: &str, p: &str, add: bool) -> Option<String> {
    let mut v: Vec<&str> = list
        .split(',')
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .collect();
    if v.contains(&p) == add {
        return None;
    }
    if add {
        v.push(p);
    } else {
        v.retain(|x| *x != p);
    }
    Some(v.join(","))
}

pub(super) const USER_COLS: &str = "id,username,code,limit_gb,used_bytes,expires_at,max_conn,enabled,protocols,nodes,notes,tg_id,created_at,last_seen,online,warned,tier,cred,strict";

pub(super) const NODE_COLS: &str = "id,name,address,endpoint,token,enabled,online,last_sync,info,note,insecure,drain,maint,accept_all,endpoint_mode,sync_state,role,allowed_tiers";

/// The tier an account's protocol list makes: what the plans' services gave (`User::service`)
/// The lowest tier whose cores cover `protocols` (3.78): vip with a protocol outside PRO (or no protocol at all, as
/// before), pro with WireGuard or AmneziaWG, else basic (only Xray / Hysteria2). Used where an account has no stored
/// tier (made before tiers, or from a typed protocol list) and as the floor of a stored one.
pub fn tier_of_protocols(protocols: &str) -> crate::access::Tier {
    use crate::access::Tier;
    let ps: Vec<&str> = protocols
        .split(',')
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .collect();
    if ps.is_empty() || ps.iter().any(|p| !crate::access::PRO_PROTOS.contains(p)) {
        Tier::Vip
    } else if ps.iter().any(|p| matches!(*p, "wg" | "awg")) {
        Tier::Pro
    } else {
        Tier::Basic
    }
}

/// An account with nothing set
#[cfg(test)]
pub(crate) fn test_user() -> User {
    User {
        id: 0,
        username: String::new(),
        code: String::new(),
        limit_gb: 0.0,
        used_bytes: 0,
        expires_at: 0,
        max_conn: 0,
        enabled: true,
        protocols: String::new(),
        nodes: String::new(),
        notes: String::new(),
        tg_id: 0,
        created_at: 0,
        last_seen: 0,
        online: 0,
        warned: 0,
        tier_raw: String::new(),
        cred: 0,
        strict: true,
    }
}
