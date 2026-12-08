//! Smart tunnel test: measures how well one transport works between two servers.
//!
//! The panel starts a short-lived test tunnel per transport. On the exit side two special targets
//! answer inside the tunnel itself (they never touch the network): `kanki:speed` (a tiny TCP
//! service for ping, download and upload) and `kanki:echo` (UDP echo). On the entry side
//! `measure` uses them to find the real ping, TCP download / upload speed and UDP loss / ping of
//! that transport. The panel then ranks the transports.

use super::mux::{now_ms, Session, Shared};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

pub const SPEED: &str = "kanki:speed";
pub const ECHO: &str = "kanki:echo";

/// Bytes moved per direction in a test (stops earlier when the time is up).
const MAX_BYTES: u32 = 16 * 1024 * 1024;
const PHASE: Duration = Duration::from_secs(2);

/// exit: address of a local speed service for ONE test stream (loopback only).
///
/// Each stream gets its own short-lived listener that serves a single connection. A shared,
/// process-wide listener would be bound to the runtime that created it and die with that runtime
/// (this broke the probe tests, which each run on their own runtime); a per-stream one lives and
/// dies with the tunnel session that asked for it.
pub async fn speed_addr() -> Option<SocketAddr> {
    let l = TcpListener::bind("127.0.0.1:0").await.ok()?;
    let a = l.local_addr().ok()?;
    tokio::spawn(async move {
        if let Ok(Ok((c, _))) = tokio::time::timeout(Duration::from_secs(15), l.accept()).await {
            // 3.85: a test is over in 20 s; a stream that stops reading or sending must not hold this task
            if tokio::time::timeout(SERVE_MAX, serve(c)).await.is_err() {
                eprintln!("tunnel test: a speed stream was cut after {:?}", SERVE_MAX);
            }
        }
    });
    Some(a)
}

/// the longest one speed stream is served
const SERVE_MAX: Duration = Duration::from_secs(25);

/// 'P' -> one byte back (repeatable) · 'D'+n -> n bytes down · 'U'+n -> read n bytes, one byte back
async fn serve(mut c: TcpStream) {
    if let Err(e) = c.set_nodelay(true) {
        eprintln!("tunnel test: speed stream: {}", e);
    }
    let mut cmd = [0u8; 1];
    let buf = vec![0x5Au8; 64 * 1024];
    loop {
        if c.read_exact(&mut cmd).await.is_err() {
            return;
        }
        match cmd[0] {
            b'P' => {
                if c.write_all(b"p").await.is_err() {
                    return;
                }
            }
            b'D' => {
                let Ok(n) = c.read_u32().await else { return };
                let mut left = n.min(MAX_BYTES) as usize;
                while left > 0 {
                    let k = left.min(buf.len());
                    if c.write_all(&buf[..k]).await.is_err() {
                        return;
                    }
                    left -= k;
                }
                if c.flush().await.is_err() {
                    return;
                }
            }
            b'U' => {
                let Ok(n) = c.read_u32().await else { return };
                let mut left = n.min(MAX_BYTES) as usize;
                let mut r = vec![0u8; 64 * 1024];
                while left > 0 {
                    match c.read(&mut r[..left.min(64 * 1024)]).await {
                        Ok(0) | Err(_) => return,
                        Ok(k) => left -= k,
                    }
                }
                if c.write_all(b"u").await.is_err() {
                    return;
                }
            }
            _ => return,
        }
    }
}

/// entry: a TCP stream that goes through the tunnel to the exit's speed service.
async fn speed_stream(s: &Arc<Session>) -> Option<TcpStream> {
    let l = TcpListener::bind("127.0.0.1:0").await.ok()?;
    let a = l.local_addr().ok()?;
    let (client, accepted) = tokio::join!(TcpStream::connect(a), l.accept());
    let client = client.ok()?;
    let (server_side, _) = accepted.ok()?;
    let s2 = s.clone();
    tokio::spawn(async move { s2.open_tcp(server_side, SPEED).await });
    if let Err(e) = client.set_nodelay(true) {
        eprintln!("tunnel test: speed stream: {}", e);
    }
    Some(client)
}

fn mbps(bytes: u64, d: Duration) -> f64 {
    let s = d.as_secs_f64().max(0.001);
    ((bytes as f64 * 8.0 / s / 1_000_000.0) * 10.0).round() / 10.0
}

/// TCP ping (median of 5), download and upload speed.
async fn tcp_test(s: &Arc<Session>) -> Result<(u64, f64, f64), String> {
    let mut c = speed_stream(s)
        .await
        .ok_or("could not open a test stream")?;
    // ping
    let mut times = vec![];
    for _ in 0..5 {
        let t = Instant::now();
        c.write_all(b"P").await.map_err(|e| e.to_string())?;
        let mut one = [0u8; 1];
        tokio::time::timeout(Duration::from_secs(5), c.read_exact(&mut one))
            .await
            .map_err(|_| "ping timeout")?
            .map_err(|e| e.to_string())?;
        times.push(t.elapsed().as_millis() as u64);
    }
    times.sort();
    let ping = times[times.len() / 2];
    drop(c);
    // download: as much as fits in the phase
    let mut c = speed_stream(s)
        .await
        .ok_or("could not open a test stream")?;
    c.write_all(b"D").await.map_err(|e| e.to_string())?;
    c.write_u32(MAX_BYTES).await.map_err(|e| e.to_string())?;
    let t = Instant::now();
    let mut got: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];
    while got < MAX_BYTES as u64 && t.elapsed() < PHASE {
        match tokio::time::timeout(
            PHASE
                .saturating_sub(t.elapsed())
                .max(Duration::from_millis(10)),
            c.read(&mut buf),
        )
        .await
        {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(k)) => got += k as u64,
        }
    }
    let down = mbps(got, t.elapsed());
    drop(c);
    // upload: send until the phase ends, then report what the exit confirmed
    let mut c = speed_stream(s)
        .await
        .ok_or("could not open a test stream")?;
    let chunk = vec![0xA5u8; 64 * 1024];
    let t = Instant::now();
    let mut sent: u64 = 0;
    let target: u64 = MAX_BYTES as u64;
    c.write_all(b"U").await.map_err(|e| e.to_string())?;
    c.write_u32(MAX_BYTES).await.map_err(|e| e.to_string())?;
    while sent < target && t.elapsed() < PHASE {
        let k = (target - sent).min(chunk.len() as u64) as usize;
        match tokio::time::timeout(
            PHASE
                .saturating_sub(t.elapsed())
                .max(Duration::from_millis(10)),
            c.write_all(&chunk[..k]),
        )
        .await
        {
            Ok(Ok(_)) => sent += k as u64,
            _ => break,
        }
    }
    let up = if sent >= target {
        // wait for the exit to confirm it received everything
        let mut one = [0u8; 1];
        match tokio::time::timeout(Duration::from_secs(10), c.read_exact(&mut one)).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(format!("upload: {}", e)),
            Err(_) => return Err("upload: the exit did not confirm in 10 s".into()),
        }
        mbps(sent, t.elapsed())
    } else {
        // the phase ended first; what was accepted by the tunnel in that time is the speed
        mbps(sent, t.elapsed())
    };
    Ok((ping, down, up))
}

/// What one echo run holds while it runs: its flow in the tunnel's table of UDP flows and the task that sends.
/// Both go when the run ends in any way (an error, a timeout around it, the test cancelled): the flow was left
/// in the table and the sender kept sending into a tunnel whose test was over.
struct EchoRun {
    shared: Arc<Shared>,
    flow: u32,
    sender: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for EchoRun {
    fn drop(&mut self) {
        if let Some(t) = self.sender.take() {
            t.abort();
        }
        self.shared
            .udp_back
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.flow);
    }
}

/// Sends `n` small packets through the tunnel to the exit's echo, `gap` apart, and waits `wait`
/// after the last one. Returns the round trip of every packet in the order they were sent (None =
/// it did not come back). The times are of a monotonic clock (milliseconds since the run began, in the
/// packet): a wall clock that steps made round trips of hours or of nothing.
async fn udp_echo(
    s: &Arc<Session>,
    shared: &Arc<Shared>,
    flow: u32,
    n: u64,
    gap: Duration,
    wait: Duration,
) -> Result<Vec<Option<u64>>, String> {
    // the tunnel delivers replies to (a, b): a sends them, b receives them
    let a = Arc::new(
        UdpSocket::bind("127.0.0.1:0")
            .await
            .map_err(|e| e.to_string())?,
    );
    let b = UdpSocket::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let b_addr = b.local_addr().map_err(|e| e.to_string())?;
    shared
        .udp_back
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(flow, (a.clone(), b_addr, now_ms()));
    let base = Instant::now();
    let ms = move || base.elapsed().as_millis() as u64;
    let mut run = EchoRun {
        shared: shared.clone(),
        flow,
        sender: None,
    };
    run.sender = Some({
        let s = s.clone();
        tokio::spawn(async move {
            for i in 0..n {
                let mut p = Vec::with_capacity(64);
                p.extend_from_slice(&i.to_be_bytes());
                p.extend_from_slice(&ms().to_be_bytes());
                p.resize(64, 0);
                s.send_udp(flow, ECHO, &p).await;
                tokio::time::sleep(gap).await;
            }
        })
    });
    let mut got: Vec<Option<u64>> = vec![None; n as usize];
    let mut back = 0u64;
    let mut buf = [0u8; 256];
    let deadline = Instant::now() + gap * n as u32 + wait;
    while Instant::now() < deadline && back < n {
        let left = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(left, b.recv_from(&mut buf)).await {
            Ok(Ok((k, _))) if k >= 16 => {
                let (Ok(ib), Ok(tb)) = (
                    <[u8; 8]>::try_from(&buf[0..8]),
                    <[u8; 8]>::try_from(&buf[8..16]),
                ) else {
                    continue;
                };
                let (i, t0) = (u64::from_be_bytes(ib), u64::from_be_bytes(tb));
                let now = ms();
                // a packet of an earlier run on this flow, or one changed on the way: not ours
                if t0 <= now && i < n && got[i as usize].is_none() {
                    got[i as usize] = Some(now - t0);
                    back += 1;
                }
            }
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(e.to_string()),
            Err(_) => break,
        }
    }
    drop(run);
    Ok(got)
}

/// UDP: 20 small packets through the tunnel and back; loss % and median ping.
async fn udp_test(s: &Arc<Session>, shared: &Arc<Shared>, flow: u32) -> Result<(f64, u64), String> {
    const N: u64 = 20;
    let got = udp_echo(
        s,
        shared,
        flow,
        N,
        Duration::from_millis(25),
        Duration::from_millis(2500),
    )
    .await?;
    let mut rtts: Vec<u64> = got.iter().flatten().copied().collect();
    rtts.sort();
    let loss = ((N - rtts.len() as u64) as f64 * 100.0 / N as f64 * 10.0).round() / 10.0;
    let ping = if rtts.is_empty() {
        0
    } else {
        rtts[rtts.len() / 2]
    };
    Ok((loss, ping))
}

/// A packet that takes longer than this is as good as lost for a game.
pub const LATE_MS: u64 = 1000;

/// The live quality of a running tunnel, as a game feels it: 20 packets of 64 bytes through the
/// tunnel and back, 50 ms apart (about 1.3 KB each way, once a minute). Lost = not back within
/// `LATE_MS`; jitter = the mean change of the round trip from one packet to the next.
pub async fn udp_quality(
    s: &Arc<Session>,
    shared: &Arc<Shared>,
    flow: u32,
) -> Result<Value, String> {
    const N: u64 = 20;
    let got = udp_echo(
        s,
        shared,
        flow,
        N,
        Duration::from_millis(50),
        Duration::from_millis(LATE_MS),
    )
    .await?;
    Ok(summarize(&got))
}

/// {n, loss, ping, jit, max} of one echo run (round trips in the order the packets were sent)
pub fn summarize(got: &[Option<u64>]) -> Value {
    let ok: Vec<u64> = got
        .iter()
        .filter_map(|r| r.filter(|&ms| ms <= LATE_MS))
        .collect();
    let n = got.len().max(1) as f64;
    let loss = ((got.len() - ok.len()) as f64 * 100.0 / n * 10.0).round() / 10.0;
    let mut sorted = ok.clone();
    sorted.sort();
    let ping = sorted.get(sorted.len() / 2).copied().unwrap_or(0);
    let jit = if ok.len() < 2 {
        0.0
    } else {
        let d: u64 = ok.windows(2).map(|w| w[0].abs_diff(w[1])).sum();
        (d as f64 / (ok.len() - 1) as f64 * 10.0).round() / 10.0
    };
    json!({ "n": got.len(), "loss": loss, "ping": ping, "jit": jit, "max": sorted.last().copied().unwrap_or(0) })
}

/// Full measurement of one transport. Never fails: errors are reported in the result.
pub async fn measure(s: Arc<Session>, shared: Arc<Shared>) -> Value {
    let t = Instant::now();
    let tcp = tokio::time::timeout(Duration::from_secs(20), tcp_test(&s))
        .await
        .unwrap_or(Err("TCP test timed out".into()));
    let udp = tokio::time::timeout(Duration::from_secs(6), udp_test(&s, &shared, 0x7FFF_FF00))
        .await
        .unwrap_or(Err("UDP test timed out".into()));
    let mut v = json!({"done": true, "secs": t.elapsed().as_secs()});
    match tcp {
        Ok((ping, down, up)) => {
            v["ping_ms"] = json!(ping);
            v["down_mbps"] = json!(down);
            v["up_mbps"] = json!(up);
        }
        Err(e) => v["tcp_error"] = json!(e),
    }
    match udp {
        Ok((loss, ping)) => {
            v["udp_loss"] = json!(loss);
            v["udp_ping_ms"] = json!(ping);
        }
        Err(e) => v["udp_error"] = json!(e),
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3.85: a run that ends in any way (here: cancelled from outside) takes its flow out of the table and stops
    /// its sender
    #[tokio::test]
    async fn an_echo_run_cut_short_leaves_nothing_behind() {
        let shared = Arc::new(Shared::default());
        let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.expect("bind"));
        let addr = sock.local_addr().expect("addr");
        shared
            .udp_back
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(7, (sock, addr, now_ms()));
        let sender = tokio::spawn(std::future::pending::<()>());
        let run = EchoRun {
            shared: shared.clone(),
            flow: 7,
            sender: Some(sender),
        };
        let h = run
            .sender
            .as_ref()
            .map(|t| t.abort_handle())
            .expect("sender");
        let f = tokio::spawn(async move {
            let _held = run;
            std::future::pending::<()>().await
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        f.abort();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(shared
            .udp_back
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty());
        assert!(h.is_finished());
    }
}
