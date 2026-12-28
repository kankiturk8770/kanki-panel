//! The names the panel's own loops look up again and again (every server's address, every minute or ten)
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// A failure nobody asked about for this long is forgotten: its server is gone, or its address changed
const FORGET_SECS: i64 = 3600;

/// (who asks, name) -> (why it failed, when it was last asked)
type Failed = HashMap<(&'static str, String), (String, i64)>;

fn failed() -> MutexGuard<'static, Failed> {
    static F: OnceLock<Mutex<Failed>> = OnceLock::new();
    F.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// The addresses of `host` (an IP is itself), asked for at most `secs`; empty when it does not resolve. A loop asks the
/// same name for ever: a failure is said when it starts and when its reason changes, not at every round (one name that
/// was gone filled the log).
pub async fn addrs_of(who: &'static str, host: &str, secs: u64) -> Vec<IpAddr> {
    match lookup(host, secs).await {
        Ok(v) => {
            failed().remove(&(who, host.to_string()));
            v
        }
        Err(e) => {
            if news(&mut failed(), who, host, &e, super::now()) {
                eprintln!("{}: {}: {}", who, host, e);
            }
            vec![]
        }
    }
}

/// One lookup of `host`: its addresses, or why there are none
pub async fn lookup(host: &str, secs: u64) -> Result<Vec<IpAddr>, String> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }
    match tokio::time::timeout(
        Duration::from_secs(secs),
        tokio::net::lookup_host((host, 443u16)),
    )
    .await
    {
        Ok(Ok(it)) => Ok(it.map(|a| a.ip()).collect()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err(format!("no answer from DNS in {} s", secs)),
    }
}

/// Notes the failure `why`: is it another one than last time?
fn news(m: &mut Failed, who: &'static str, host: &str, why: &str, now: i64) -> bool {
    m.retain(|_, (_, at)| now - *at < FORGET_SECS);
    let was = m.insert((who, host.to_string()), (why.to_string(), now));
    was.is_none_or(|(w, _)| w != why)
}

#[cfg(test)]
mod names_tests {
    use super::*;

    /// A name that does not resolve is one line in the log, not one every round; nothing of it stays once nobody asks
    #[test]
    fn a_name_that_is_gone_is_said_once() {
        let mut m = Failed::new();
        assert!(news(&mut m, "direct", "old.example.com", "not known", 100));
        for t in 1..20 {
            assert!(!news(
                &mut m,
                "direct",
                "old.example.com",
                "not known",
                100 + t * 300
            ));
        }
        // another reason, another loop and another name are news
        assert!(news(&mut m, "direct", "old.example.com", "no answer", 6000));
        assert!(news(
            &mut m,
            "exitgeo",
            "old.example.com",
            "no answer",
            6000
        ));
        assert!(news(&mut m, "direct", "new.example.com", "no answer", 6000));
        assert_eq!(m.len(), 3);
        // the server was deleted: its name is asked no more
        assert!(!news(
            &mut m,
            "direct",
            "new.example.com",
            "no answer",
            6000 + FORGET_SECS - 1
        ));
        assert!(!news(
            &mut m,
            "direct",
            "new.example.com",
            "no answer",
            6000 + FORGET_SECS + 1
        ));
        assert_eq!(m.len(), 1);
    }

    #[tokio::test]
    async fn an_address_needs_no_dns() {
        assert_eq!(
            lookup("2001:db8::7", 1).await.unwrap(),
            vec!["2001:db8::7".parse::<IpAddr>().unwrap()]
        );
    }
}
