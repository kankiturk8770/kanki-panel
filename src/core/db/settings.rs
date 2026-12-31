//! The settings: what each is when nothing was set, sealed when it is a secret
use super::*;

impl Db {
    // ---------------- تنظیمات
    /// The protocols an account of a plan's tier gets ('basic', 'pro' or 'vip'; the names before 3.78 read too). The
    /// tier decides, never the «New user» defaults: basic = Xray (and Hysteria2, setting `v2ray_protocols`), pro =
    /// AmneziaWG and WireGuard, vip = every core.
    pub fn service_protocols(&self, service: &str) -> String {
        match crate::access::Tier::of_service(service) {
            crate::access::Tier::Basic if self.get("v2ray_protocols").contains("hy2") => {
                "xray,hy2".into()
            }
            crate::access::Tier::Basic => "xray".into(),
            crate::access::Tier::Pro => "awg,wg".into(),
            crate::access::Tier::Vip => crate::access::VIP_PROTOS.join(","),
        }
    }

    /// The value stored under `k` exactly as it is in the database (still sealed), None when there is none
    pub fn stored(&self, k: &str) -> Result<Option<String>, String> {
        self.with(|c| {
            c.query_row("SELECT v FROM settings WHERE k=?1", params![k], |r| {
                r.get::<_, String>(0)
            })
            .optional()
        })
        .map_err(|e| e.to_string())
    }

    /// Whether accounts are held to their number of devices (one switch for everyone, on until it is switched off)
    pub fn conn_limit_on(&self) -> bool {
        self.get("conn_limit_on") != "0"
    }

    pub fn get(&self, k: &str) -> String {
        self.stored(k)
            .unwrap_or_else(|e| {
                eprintln!("db: setting {} not read: {}", k, e);
                None
            })
            .map(|v| {
                if crate::secrets::sealed_setting(k) {
                    crate::secrets::opened(k, &v)
                } else {
                    v
                }
            })
            .unwrap_or_else(|| default_setting(k).to_string())
    }

    /// The JSON kept under `k`. None = nothing is stored; an Err is a value that is there and cannot be read, which is
    /// never the same as nothing
    pub fn read_json<T: serde::de::DeserializeOwned>(&self, k: &str) -> Result<Option<T>, String> {
        let Some(v) = self.stored(k)? else {
            return Ok(None);
        };
        let v = if crate::secrets::sealed_setting(k) {
            crate::secrets::open(k, &v)?
        } else {
            v
        };
        if v.trim().is_empty() {
            return Ok(None);
        }
        serde_json::from_str(&v)
            .map(Some)
            .map_err(|e| format!("setting {}: {}", k, e))
    }

    /// `read_json` for a caller that goes on with the default; the reason is logged
    pub fn json<T: serde::de::DeserializeOwned + Default>(&self, k: &str) -> T {
        self.read_json(k)
            .unwrap_or_else(|e| {
                eprintln!("db: not read: {}", e);
                None
            })
            .unwrap_or_default()
    }

    /// Keeps `v` under `k`. A stored value that cannot be read is not replaced (and that is logged): what is saved then
    /// was made from the default, and would wipe everything that is there
    pub fn save_json<T>(&self, k: &str, v: &T)
    where
        T: serde::Serialize + serde::de::DeserializeOwned,
    {
        let text = self
            .read_json::<T>(k)
            .and_then(|_| serde_json::to_string(v).map_err(|e| format!("setting {}: {}", k, e)));
        match text {
            Ok(t) => self.set(k, &t),
            Err(e) => eprintln!("db: not saved, what is stored stays: {}", e),
        }
    }

    /// See `vacuum_into`
    pub fn copy_to(&self, path: &str) -> Result<(), String> {
        self.with(|c| vacuum_into(c, path))
    }

    /// Removes a setting (gone from the table, not left empty)
    pub fn del(&self, k: &str) {
        if let Err(e) = self.exec("DELETE FROM settings WHERE k=?1", &[&k]) {
            eprintln!("db: setting {} not removed: {}", k, e);
        }
    }

    /// The names of the settings that start with `prefix`
    pub fn keys_with(&self, prefix: &str) -> Vec<String> {
        let r = self.with(|c| -> rusqlite::Result<Vec<String>> {
            let mut st = c.prepare("SELECT k FROM settings WHERE substr(k,1,length(?1))=?1")?;
            let v = st.query_map([prefix], |r| r.get(0))?.collect();
            v
        });
        r.unwrap_or_else(|e| {
            eprintln!("db: settings {}*: {}", prefix, e);
            vec![]
        })
    }

    pub fn set(&self, k: &str, v: &str) {
        // 3.68: secrets are stored sealed (secrets.rs); everything else as it is
        let stored = if crate::secrets::sealed_setting(k) {
            crate::secrets::seal(k, v)
        } else {
            v.to_string()
        };
        let r = self.with(|c| {
            c.execute(
                "INSERT INTO settings(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
                params![k, stored],
            )
        });
        if let Err(e) = r {
            eprintln!("db: setting {} not saved: {}", k, e);
        }
    }

    pub fn on(&self, k: &str) -> bool {
        self.get(k) == "1"
    }
}

fn default_setting(k: &str) -> &'static str {
    match k {
        "dns" => "1.1.1.1, 8.8.8.8",
        "mtu" => "1380",
        "mtu_auto" => "1",
        "mtu_budget" => "1380",
        "default_protocols" => "wg,awg,hy2",
        // 3.70: the tier of a user made in the panel without one (its protocols come from the tier)
        "default_tier" => "vip",
        // 3.78: the trade-in credit of a mid-cycle upgrade, percent of what is left of the paid price
        "upgrade_credit_pct" => "85",
        // what a 'v2ray' plan gives: the links the v2ray clients read (Xray and Hysteria2)
        "v2ray_protocols" => "xray,hy2",
        "wg_tunnel_on" => "1",
        "panel_name" => "Kanki Panel",
        "lang" => "fa",
        "theme" => "dark",
        "color" => "gold",
        "refresh" => "15",
        "session_hours" => "24",
        "awg_compat" => "0",
        "sales_on" => "1",
        "cp_on" => "1",
        "mini_menu" => "1",
        "trial_on" => "1",
        "card_on" => "1",
        // the free trial, one a person, of the kind they choose, each with its own size: the Kanki app 2 GB for 3 days,
        // V2Ray and Amnezia / WireGuard 500 MB for 2 hours
        "trial_vip" | "trial_basic" | "trial_pro" => "1",
        "trial_vip_mb" => "2048",
        "trial_vip_hours" => "72",
        "trial_basic_mb" | "trial_pro_mb" => "500",
        "trial_basic_hours" | "trial_pro_hours" => "2",
        "ref_gb" => "5",
        "ref_days" => "7",
        "ref_pct" => "10",
        "ref_new_pct" => "10",
        "trial_offer_pct" => "15",
        "trial_offer_hours" => "48",
        "back_pct" => "20",
        "back_hours" => "48",
        "renew_bonus_pct" => "10",
        "warn_on" => "1",
        "backup_on" => "1",
        "def_gb" => "30",
        "def_days" => "30",
        "def_conns" => "1",
        _ => "",
    }
}
