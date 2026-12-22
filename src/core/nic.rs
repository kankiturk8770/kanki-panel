//! The bytes this machine really received and sent through its network card.
//!
//! The card's own counter also holds what a datacenter network shouts at every machine (ARP, IPv6 neighbour
//! discovery, other broadcast): on a quiet server that was 10 GB a day nobody used and nobody pays for. The kernel's
//! IP counters leave the ARP out and name the broadcast part, but they cover every interface, the loopback and the
//! VPN interfaces included. So: what IP received, less its broadcast and multicast, less what came in on the other
//! interfaces, and never more than the card itself counted. Sent bytes are the card's own (this machine shouts
//! almost nothing).

/// One reading of the card that carries the real traffic
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Nic {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
    /// the network's own noise is taken out of `rx` (false: this kernel does not name it)
    pub clean: bool,
}

/// Interfaces that carry no traffic of their own
fn is_virtual(n: &str) -> bool {
    [
        "lo", "wg", "awg", "tun", "tap", "docker", "veth", "br-", "virbr", "gre", "kgre", "ip6",
        "sit", "erspan",
    ]
    .iter()
    .any(|p| n.starts_with(*p))
}

/// The interface of the default route in /proc/net/route
fn default_iface(route: &str) -> &str {
    route
        .lines()
        .skip(1)
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            Some((f.next()?, f.next()?))
        })
        .find(|(_, dst)| *dst == "00000000")
        .map(|(name, _)| name)
        .unwrap_or("")
}

/// (name, received, sent) of every interface in /proc/net/dev
fn interfaces(dev: &str) -> Vec<(&str, u64, u64)> {
    dev.lines()
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            let f: Vec<u64> = rest
                .split_whitespace()
                .map_while(|x| x.parse().ok())
                .collect();
            Some((name.trim(), *f.first()?, *f.get(8)?))
        })
        .collect()
}

/// A counter of the `IpExt:` pair of lines (names, then values) of /proc/net/netstat
fn ip_ext(netstat: &str, name: &str) -> Option<u64> {
    let mut l = netstat.lines().filter_map(|l| l.strip_prefix("IpExt:"));
    let (names, values) = (l.next()?, l.next()?);
    let at = names.split_whitespace().position(|x| x == name)?;
    values.split_whitespace().nth(at)?.parse().ok()
}

/// A counter of /proc/net/snmp6 (0 = no IPv6 here)
fn snmp6(text: &str, name: &str) -> u64 {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            Some((f.next()?, f.next()?))
        })
        .find(|(n, _)| *n == name)
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0)
}

fn from_text(route: &str, dev: &str, netstat: &str, snmp6_text: &str) -> Nic {
    let ifs = interfaces(dev);
    let def = default_iface(route);
    let Some((name, raw, tx)) = ifs.iter().find(|x| x.0 == def).copied().or_else(|| {
        ifs.iter()
            .filter(|x| !is_virtual(x.0))
            .max_by_key(|x| x.1.saturating_add(x.2))
            .copied()
    }) else {
        return Nic::default();
    };
    let v4 = |n: &str| ip_ext(netstat, n);
    let real = match (v4("InOctets"), v4("InMcastOctets"), v4("InBcastOctets")) {
        (Some(all), Some(mc), Some(bc)) => {
            let v6 = snmp6(snmp6_text, "Ip6InOctets")
                .saturating_sub(snmp6(snmp6_text, "Ip6InMcastOctets"));
            let others: u64 = ifs
                .iter()
                .filter(|x| x.0 != name)
                .fold(0, |a, x| a.saturating_add(x.1));
            Some(
                all.saturating_sub(mc)
                    .saturating_sub(bc)
                    .saturating_add(v6)
                    .saturating_sub(others)
                    .min(raw),
            )
        }
        _ => None,
    };
    Nic {
        name: name.to_string(),
        rx: real.unwrap_or(raw),
        tx,
        clean: real.is_some(),
    }
}

/// The card now (all zero where /proc cannot be read)
pub fn read() -> Nic {
    let f = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    // the interfaces first: what arrives between two reads then only adds, it never takes away
    let dev = f("/proc/net/dev");
    from_text(
        &f("/proc/net/route"),
        &dev,
        &f("/proc/net/netstat"),
        &f("/proc/net/snmp6"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTE: &str = "Iface\tDestination\tGateway\neth0\t00000000\t0102A8C0\n";

    fn dev(eth_rx: u64, lo: u64, wg: u64) -> String {
        format!(
            "Inter-|   Receive  |  Transmit\n face |bytes packets errs|bytes packets\n    lo: {lo} 1 0 0 0 0 0 0 {lo} 1 0 0 0 0 0 0\n  eth0: {eth_rx} 9 0 0 0 0 0 0 777 9 0 0 0 0 0 0\n   wg0: {wg} 2 0 0 0 0 0 0 5 2 0 0 0 0 0 0\n"
        )
    }

    fn netstat(all: u64, mc: u64, bc: u64) -> String {
        format!("TcpExt: A B\nTcpExt: 1 2\nIpExt: InNoRoutes InOctets InMcastOctets InBcastOctets\nIpExt: 0 {all} {mc} {bc}\n")
    }

    #[test]
    fn the_networks_own_noise_is_not_traffic() {
        // the numbers of a real quiet server: 246 GB on the card, 14 GB of it ours
        let n = from_text(
            ROUTE,
            &dev(245_961_604_231, 14_070_097_576, 0),
            &netstat(28_356_904_042, 1_000, 2_000),
            "Ip6InOctets 23708245660\nIp6InMcastOctets 23707685696\n",
        );
        assert_eq!((n.name.as_str(), n.tx, n.clean), ("eth0", 777, true));
        assert_eq!(n.rx, 28_356_904_042 - 3_000 + 559_964 - 14_070_097_576);
    }

    #[test]
    fn vpn_and_loopback_bytes_are_not_counted_twice() {
        // 100 came in on the card, 90 of them left the VPN interface again as inner packets, 40 were local
        let n = from_text(ROUTE, &dev(104, 40, 90), &netstat(230, 0, 0), "");
        assert_eq!(n.rx, 100);
        // never more than the card itself counted, never below zero
        assert_eq!(
            from_text(ROUTE, &dev(50, 0, 0), &netstat(80, 0, 0), "").rx,
            50
        );
        assert_eq!(
            from_text(ROUTE, &dev(50, 90, 0), &netstat(80, 0, 0), "").rx,
            0
        );
    }

    #[test]
    fn a_kernel_without_the_counters_gives_the_cards_own() {
        let n = from_text(ROUTE, &dev(50, 90, 0), "TcpExt: A\nTcpExt: 1\n", "");
        assert_eq!((n.rx, n.clean), (50, false));
        // no default route: the busiest real interface; nothing readable: all zero
        assert_eq!(from_text("", &dev(50, 900, 900), "", "").name, "eth0");
        assert_eq!(from_text("", "", "", ""), Nic::default());
    }
}
