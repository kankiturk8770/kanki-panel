//! The machine: its load, memory, disk and network
use super::*;

/// 3.71: the CPU cores of this machine: the `processor` lines of /proc/cpuinfo, else what the process may use
/// (some ARM kernels and containers list none), never 0
pub(super) fn cpu_count() -> usize {
    let n = std::fs::read_to_string("/proc/cpuinfo")
        .map(|s| s.lines().filter(|l| l.starts_with("processor")).count())
        .unwrap_or(0);
    if n > 0 {
        n
    } else {
        std::thread::available_parallelism()
            .map(|x| x.get())
            .unwrap_or(1)
    }
}

/// CPU, memory, disk and connections of this server, sent with the node info so the panel can judge its health
pub fn node_stats() -> Value {
    let load: Vec<f64> = read("/proc/loadavg")
        .split_whitespace()
        .take(3)
        .filter_map(|x| x.parse().ok())
        .collect();
    let cores = cpu_count();
    let (mut mt, mut ma, mut swt, mut swf) = (0f64, 0f64, 0f64, 0f64);
    for l in read("/proc/meminfo").lines() {
        let v: f64 = l
            .split_whitespace()
            .nth(1)
            .and_then(|x| x.parse().ok())
            .unwrap_or(0.0);
        if l.starts_with("MemTotal:") {
            mt = v;
        }
        if l.starts_with("MemAvailable:") {
            ma = v;
        }
        if l.starts_with("SwapTotal:") {
            swt = v;
        }
        if l.starts_with("SwapFree:") {
            swf = v;
        }
    }
    let df: Vec<String> = sh("df", &["-B1", "--output=size,used", "/"])
        .lines()
        .nth(1)
        .unwrap_or("")
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();
    let (dt, du): (f64, f64) = (
        df.first().and_then(|x| x.parse().ok()).unwrap_or(0.0),
        df.get(1).and_then(|x| x.parse().ok()).unwrap_or(0.0),
    );
    let up: f64 = read("/proc/uptime")
        .split_whitespace()
        .next()
        .and_then(|x| x.parse().ok())
        .unwrap_or(0.0);
    json!({
        "cores": cores, "load": load,
        "cpu": ((load.first().copied().unwrap_or(0.0) / cores as f64) * 100.0).min(100.0).round(),
        "mem_total": mt * 1024.0, "mem_used": (mt - ma) * 1024.0,
        "swap_total": swt * 1024.0, "swap_used": (swt - swf) * 1024.0,
        "disk_total": dt, "disk_used": du, "uptime": up,
        "tcp": count_socks("/proc/net/tcp", "01") + count_socks("/proc/net/tcp6", "01"),
        "udp": count_socks("/proc/net/udp", "") + count_socks("/proc/net/udp6", ""),
        // the byte counters of the network card, for the traffic table of the servers (3.45.0)
        "net": nic_sample(),
        "os": crate::agents::upkeep::report(),
    })
}

/// The real network card of this machine and its byte counters since boot: {if, rx, tx, boot}.
/// Everything this server moves goes through it (VPN users, tunnels in and out, the panel), so the
/// panel turns two of these into what the server really used (`srvtraffic`). `boot` tells a reboot
/// (the counters start again from 0) from a counter that only went back by mistake.
pub fn nic_sample() -> Value {
    let n = crate::nic::read();
    json!({ "if": n.name, "rx": n.rx, "tx": n.tx, "clean": n.clean, "boot": read("/proc/sys/kernel/random/boot_id").trim() })
}

pub(super) async fn system(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "admin");
    // systemctl for every service, df and ip: off the async workers (the dashboard asks often)
    match tokio::task::spawn_blocking(system_info).await {
        Ok(v) => Json(v).into_response(),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "system info failed"),
    }
}

pub(super) fn system_info() -> Value {
    let load: Vec<f64> = read("/proc/loadavg")
        .split_whitespace()
        .take(3)
        .filter_map(|x| x.parse().ok())
        .collect();
    let cpus = cpu_count();
    let mut mt = 0f64;
    let mut ma = 0f64;
    for l in read("/proc/meminfo").lines() {
        let v: f64 = l
            .split_whitespace()
            .nth(1)
            .and_then(|x| x.parse().ok())
            .unwrap_or(0.0);
        if l.starts_with("MemTotal:") {
            mt = v;
        }
        if l.starts_with("MemAvailable:") {
            ma = v;
        }
    }
    let df: Vec<String> = sh("df", &["-B1", "--output=size,used", "/"])
        .lines()
        .nth(1)
        .unwrap_or("")
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();
    let (dt, du): (f64, f64) = (
        df.first().and_then(|x| x.parse().ok()).unwrap_or(0.0),
        df.get(1).and_then(|x| x.parse().ok()).unwrap_or(0.0),
    );
    let up: f64 = read("/proc/uptime")
        .split_whitespace()
        .next()
        .and_then(|x| x.parse().ok())
        .unwrap_or(0.0);
    let nic = crate::nic::read();
    json!({
        "cpu": ((load.first().copied().unwrap_or(0.0) / cpus as f64) * 100.0).min(100.0).round(),
        "load": load, "cores": cpus,
        "mem_total": mt * 1024.0, "mem_used": (mt - ma) * 1024.0,
        "disk_total": dt, "disk_used": du, "uptime": up,
        "net_rx": nic.rx, "net_tx": nic.tx, "iface": nic.name,
        "services": service_states(), "version": crate::VERSION,
    })
}

// ---------------------------------------------------------------- live metrics (the dashboard polls this every few seconds)
/// Sockets listed in /proc/net/{tcp,udp}[6]. `state` is the hex TCP state ("01" established, "0A" listening); empty = all
pub(super) fn count_socks(path: &str, state: &str) -> i64 {
    read(path)
        .lines()
        .skip(1)
        .filter(|l| state.is_empty() || l.split_whitespace().nth(3) == Some(state))
        .count() as i64
}

pub(super) async fn live(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "admin");
    // cumulative CPU jiffies: the browser turns two samples into a real CPU percentage
    let stat = read("/proc/stat");
    let cf: Vec<f64> = stat
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .skip(1)
        .filter_map(|x| x.parse().ok())
        .collect();
    let cpu_total: f64 = cf.iter().take(8).sum();
    let cpu_idle: f64 = cf.get(3).copied().unwrap_or(0.0) + cf.get(4).copied().unwrap_or(0.0);
    let load: Vec<f64> = read("/proc/loadavg")
        .split_whitespace()
        .take(3)
        .filter_map(|x| x.parse().ok())
        .collect();
    let cores = cpu_count();
    let (mut mt, mut ma, mut swt, mut swf) = (0f64, 0f64, 0f64, 0f64);
    for l in read("/proc/meminfo").lines() {
        let v: f64 = l
            .split_whitespace()
            .nth(1)
            .and_then(|x| x.parse().ok())
            .unwrap_or(0.0);
        if l.starts_with("MemTotal:") {
            mt = v;
        }
        if l.starts_with("MemAvailable:") {
            ma = v;
        }
        if l.starts_with("SwapTotal:") {
            swt = v;
        }
        if l.starts_with("SwapFree:") {
            swf = v;
        }
    }
    let nic = crate::nic::read();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let up: f64 = read("/proc/uptime")
        .split_whitespace()
        .next()
        .and_then(|x| x.parse().ok())
        .unwrap_or(0.0);
    let host = read("/proc/sys/kernel/hostname").trim().to_string();
    let kernel = read("/proc/sys/kernel/osrelease").trim().to_string();
    let tcp_est = count_socks("/proc/net/tcp", "01") + count_socks("/proc/net/tcp6", "01");
    let tcp_listen = count_socks("/proc/net/tcp", "0A") + count_socks("/proc/net/tcp6", "0A");
    let udp = count_socks("/proc/net/udp", "") + count_socks("/proc/net/udp6", "");
    Json(json!({
        "ts": ts, "uptime": up, "cores": cores, "load": load, "host": host, "kernel": kernel,
        "cpu_total": cpu_total, "cpu_idle": cpu_idle,
        "mem_total": mt * 1024.0, "mem_used": (mt - ma) * 1024.0,
        "swap_total": swt * 1024.0, "swap_used": (swt - swf) * 1024.0,
        "iface": nic.name, "net_rx": nic.rx, "net_tx": nic.tx,
        "tcp_est": tcp_est, "tcp_listen": tcp_listen, "udp": udp,
    }))
    .into_response()
}
