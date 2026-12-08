//! End-to-end tests: a real entry and a real exit on this machine, TCP and UDP through the tunnel.
//! They run on GitHub Actions before every release, so a broken tunnel never gets published.

use super::engine::{Running, Spec};
use rand::RngCore;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

// Test ports are 21000-24999: below Linux's ephemeral range (32768-60999), so an outgoing
// connection of another test running at the same time can never take one first (AddrInUse).
async fn tcp_echo(port: u16) {
    let l = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut b = vec![0u8; 8192];
                loop {
                    let n = match s.read(&mut b).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    if s.write_all(&b[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
}

async fn udp_echo(port: u16) {
    let s = UdpSocket::bind(("127.0.0.1", port)).await.unwrap();
    tokio::spawn(async move {
        let mut b = vec![0u8; 65536];
        loop {
            let (n, from) = s.recv_from(&mut b).await.unwrap();
            let _ = s.send_to(&b[..n], from).await;
        }
    });
}

fn pair(transport: &str, mode: &str, base: u16, token_exit: &str) -> (Spec, Spec) {
    let common = Spec {
        id: format!("t{}", base),
        name: "test".into(),
        mode: mode.into(),
        transport: transport.into(),
        port: base,
        token: "token-for-tests-0123456789".into(),
        conns: 3,
        path: "/kt".into(),
        tcp: vec![format!("{}:{}", base + 1, base + 2)],
        udp: vec![format!("{}:{}", base + 3, base + 4)],
        target: "127.0.0.1".into(),
        ..Default::default()
    };
    let mut entry = common.clone();
    entry.role = "entry".into();
    let mut exit = common;
    exit.role = "exit".into();
    exit.token = token_exit.into();
    // the dialing side needs the listening side's address
    entry.remote = format!("127.0.0.1:{}", base);
    exit.remote = format!("127.0.0.1:{}", base);
    (entry, exit)
}

async fn wait_links(r: &Running, want: usize) -> bool {
    for _ in 0..100 {
        if r.status().links >= want {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

async fn check_tcp(port: u16, size: usize) {
    let mut data = vec![0u8; size];
    rand::thread_rng().fill_bytes(&mut data);
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let (mut r, mut w) = s.split();
    let send = data.clone();
    let writer = async move {
        w.write_all(&send).await.unwrap();
    };
    let reader = async move {
        let mut got = vec![0u8; size];
        r.read_exact(&mut got).await.unwrap();
        got
    };
    let (_, got) = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(writer, reader)
    })
    .await
    .expect("tcp echo timed out");
    assert!(got == data, "TCP data came back different");
}

async fn check_udp(port: u16) {
    let c = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    c.connect(("127.0.0.1", port)).await.unwrap();
    let mut ok = 0;
    for i in 0..20u32 {
        let msg = format!("kanki-udp-{}", i);
        c.send(msg.as_bytes()).await.unwrap();
        let mut b = vec![0u8; 2048];
        if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(1500), c.recv(&mut b)).await {
            if &b[..n] == msg.as_bytes() {
                ok += 1;
            }
        }
    }
    assert!(ok >= 18, "only {} of 20 UDP packets came back", ok);
}

async fn run_case(transport: &str, mode: &str, base: u16) {
    run_case_with(transport, mode, base, |_| {}).await;
}

/// Same as `run_case`, with a change to both sides (for example an SNI spoof).
async fn run_case_with(transport: &str, mode: &str, base: u16, tweak: impl Fn(&mut Spec)) {
    tcp_echo(base + 2).await;
    udp_echo(base + 4).await;
    let (mut es, mut xs) = pair(transport, mode, base, "token-for-tests-0123456789");
    tweak(&mut es);
    tweak(&mut xs);
    let entry = Running::start(es);
    let exit = Running::start(xs);
    let want = if transport == "tcp" { 1 } else { 3 };
    assert!(
        wait_links(&entry, want).await,
        "{} {}: entry got no links: {:?}",
        transport,
        mode,
        entry.status().error
    );
    assert!(
        wait_links(&exit, want).await,
        "{} {}: exit got no links: {:?}",
        transport,
        mode,
        exit.status().error
    );
    // several connections at once, small and large
    let mut jobs = vec![];
    for size in [10usize, 70_000, 1_500_000, 3_000] {
        jobs.push(tokio::spawn(check_tcp(base + 1, size)));
    }
    for j in jobs {
        j.await.unwrap();
    }
    check_udp(base + 3).await;
    let st = entry.status();
    assert!(
        st.tx_bytes > 1_000_000 && st.rx_bytes > 1_000_000,
        "counters: {:?}",
        st
    );
    entry.stop().await;
    exit.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_tcpmux_reverse() {
    run_case("tcpmux", "reverse", 21000).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_tcp_reverse() {
    run_case("tcp", "reverse", 21100).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_ws_reverse() {
    run_case("ws", "reverse", 21200).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_wss_reverse() {
    run_case("wss", "reverse", 21300).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_tcpmux_direct() {
    run_case("tcpmux", "direct", 21400).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_wss_direct() {
    run_case("wss", "direct", 21500).await;
}

// SNI spoof: several names (each link takes another), Host header and a split TLS hello
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_wss_spoof_reverse() {
    run_case_with("wss", "reverse", 23000, |s| {
        s.sni = "www.google.com, www.bing.com".into();
        s.host = "cdn.example.org".into();
        s.frag = true;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_wss_spoof_direct() {
    run_case_with("wss", "direct", 23100, |s| {
        s.sni = "www.microsoft.com".into();
        s.frag = true;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_quic_spoof_reverse() {
    run_case_with("quic", "reverse", 23200, |s| {
        s.sni = "www.cloudflare.com, www.apple.com".into()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_ws_host_reverse() {
    run_case_with("ws", "reverse", 23300, |s| {
        s.host = "www.example.com".into()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_quic_reverse() {
    run_case("quic", "reverse", 21800).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_kcp_reverse() {
    run_case("kcp", "reverse", 21900).await;
}

// ---------------------------------------------------------------- hq / h2 / dual

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_hq_reverse() {
    run_case("hq", "reverse", 24000).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_hq_direct_spoof() {
    run_case_with("hq", "direct", 24100, |s| {
        s.sni = "www.microsoft.com, www.apple.com".into()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_h2_reverse() {
    run_case("h2", "reverse", 24200).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_h2_direct_spoof() {
    run_case_with("h2", "direct", 24300, |s| {
        s.sni = "www.cloudflare.com".into();
        s.host = "www.cloudflare.com".into();
        s.frag = true;
    })
    .await;
}

/// `dual` with both layers available: the masked QUIC path must win, and UDP must not be marked bad.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_dual_uses_hq_when_udp_works() {
    let base = 24400;
    run_case("dual", "direct", base).await;
    assert!(
        !super::dual::udp_is_bad(&format!("127.0.0.1:{}", base)),
        "UDP works here, it must not be marked bad"
    );
}

/// `dual` when UDP does not get through: the server here only has the TCP layer (`h2`), so the
/// masked QUIC attempt gets no answer and the HTTP/2 layer must carry the tunnel.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_dual_falls_back_to_h2() {
    let base = 24500;
    tcp_echo(base + 2).await;
    udp_echo(base + 4).await;
    let (es, mut xs) = pair("dual", "direct", base, "token-for-tests-0123456789");
    // direct mode: the exit listens; give it only the TCP layer
    xs.transport = "h2".into();
    let exit = Running::start(xs);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let entry = Running::start(es);
    assert!(
        wait_links(&entry, 3).await,
        "dual did not fall back to h2: {:?}",
        entry.status().error
    );
    assert!(
        wait_links(&exit, 3).await,
        "exit got no links: {:?}",
        exit.status().error
    );
    check_tcp(base + 1, 400_000).await;
    check_udp(base + 3).await;
    assert!(
        super::dual::udp_is_bad(&format!("127.0.0.1:{}", base)),
        "the dead UDP path must be remembered"
    );
    entry.stop().await;
    exit.stop().await;
}

/// The `hq` port gives no answer to anything that is not masked with the token's key.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_hq_is_silent_to_scanners() {
    let base = 24600;
    tcp_echo(base + 2).await;
    udp_echo(base + 4).await;
    let (es, xs) = pair("hq", "reverse", base, "token-for-tests-0123456789");
    // reverse mode: the entry listens
    let entry = Running::start(es);
    tokio::time::sleep(Duration::from_millis(700)).await;
    let scanner = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    scanner.connect(("127.0.0.1", base)).await.unwrap();
    // something that looks like a QUIC Initial, an HTTP request, and plain noise
    let mut quic_like = vec![0u8; 1200];
    quic_like[0] = 0xc0;
    quic_like[1..5].copy_from_slice(&[0, 0, 0, 1]);
    let mut noise = vec![0u8; 300];
    rand::thread_rng().fill_bytes(&mut noise);
    let http = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n".to_vec();
    for pkt in [quic_like, http, noise] {
        scanner.send(&pkt).await.unwrap();
        let mut b = vec![0u8; 2048];
        let got = tokio::time::timeout(Duration::from_millis(600), scanner.recv(&mut b)).await;
        assert!(
            !matches!(got, Ok(Ok(_))),
            "the hq port answered a stranger's packet"
        );
    }
    // and the real exit still gets in afterwards
    let exit = Running::start(xs);
    assert!(
        wait_links(&entry, 3).await,
        "entry got no links after the scan: {:?}",
        entry.status().error
    );
    check_tcp(base + 1, 50_000).await;
    entry.stop().await;
    exit.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_wrong_token_is_refused_hq_and_h2() {
    for (tr, base) in [("hq", 44700u16), ("h2", 44750u16)] {
        let (es, xs) = pair(tr, "reverse", base, "a-different-token-xxxxxxxxx");
        let entry = Running::start(es);
        let exit = Running::start(xs);
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert_eq!(
            entry.status().links,
            0,
            "{}: a wrong token must not connect",
            tr
        );
        assert_eq!(
            exit.status().links,
            0,
            "{}: a wrong token must not connect",
            tr
        );
        entry.stop().await;
        exit.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_wrong_token_is_refused() {
    let base = 21600;
    let (es, xs) = pair("tcpmux", "reverse", base, "a-different-token-xxxxxxxxx");
    let entry = Running::start(es);
    let exit = Running::start(xs);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(entry.status().links, 0, "a wrong token must not connect");
    assert_eq!(exit.status().links, 0, "a wrong token must not connect");
    entry.stop().await;
    exit.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_reconnects_after_exit_restart() {
    let base = 21700;
    tcp_echo(base + 2).await;
    udp_echo(base + 4).await;
    let (es, xs) = pair("tcpmux", "reverse", base, "token-for-tests-0123456789");
    let entry = Running::start(es);
    let exit = Running::start(xs.clone());
    assert!(wait_links(&entry, 3).await);
    exit.stop().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let exit = Running::start(xs);
    assert!(wait_links(&exit, 3).await, "exit did not come back");
    tokio::time::sleep(Duration::from_millis(500)).await;
    check_tcp(base + 1, 200_000).await;
    entry.stop().await;
    exit.stop().await;
}

/// A stand-in for the CDN edge: it ends TLS (any name works) and passes the bytes on to the origin.
async fn fake_cdn(front: u16, origin: u16) {
    let acc = super::link::tls_acceptor("", "").unwrap();
    let l = TcpListener::bind(("127.0.0.1", front)).await.unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = l.accept().await else {
                break;
            };
            let acc = acc.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acc.accept(tcp).await else {
                    return;
                };
                let Ok(mut up) = TcpStream::connect(("127.0.0.1", origin)).await else {
                    return;
                };
                let _ = tokio::io::copy_bidirectional(&mut tls, &mut up).await;
            });
        }
    });
}

/// Whitelist mode: the entry reaches the exit only through a CDN edge (TLS with a front name,
/// WebSocket with the CDN host, ClientHello in tiny pieces); the exit listens on plain WebSocket.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_cdn_direct() {
    let base = 22500;
    tcp_echo(base + 2).await;
    udp_echo(base + 4).await;
    fake_cdn(base + 5, base).await;
    let (mut es, xs) = pair("cdn", "direct", base, "token-for-tests-0123456789");
    // two edge addresses: the first is dead, the dialer must move on to the second
    es.remote = format!("127.0.0.1:{},127.0.0.1:{}", base + 6, base + 5);
    es.sni = "front.example.test".into();
    es.host = "cdn.example.test".into();
    es.frag = true;
    let entry = Running::start(es);
    let exit = Running::start(xs);
    assert!(
        wait_links(&entry, 3).await,
        "cdn: entry got no links: {:?}",
        entry.status().error
    );
    assert!(
        wait_links(&exit, 3).await,
        "cdn: exit got no links: {:?}",
        exit.status().error
    );
    check_tcp(base + 1, 300_000).await;
    check_udp(base + 3).await;
    entry.stop().await;
    exit.stop().await;
}

#[test]
fn ports_parse() {
    let p = super::engine::parse_ports(&[
        "443".into(),
        "8443:443".into(),
        "1000-1002".into(),
        "x".into(),
    ]);
    assert_eq!(
        p,
        vec![
            (443, 443),
            (1000, 1000),
            (1001, 1001),
            (1002, 1002),
            (8443, 443)
        ]
    );
}

/// Smart tunnel: the entry measures ping, TCP speed and UDP loss through a test tunnel.
async fn probe_case(transport: &str, base: u16) {
    probe_case_strict(transport, base, transport != "kcp").await
}

async fn probe_case_strict(transport: &str, base: u16, want_throughput: bool) {
    let (mut entry, mut exit) = pair(transport, "reverse", base, "token-for-tests-0123456789");
    for s in [&mut entry, &mut exit] {
        s.probe = true;
        s.tcp.clear();
        s.udp.clear();
    }
    let e = Running::start(entry);
    let x = Running::start(exit);
    let mut res = None;
    for _ in 0..600 {
        if let Some(p) = e.status().probe {
            if p["done"].as_bool() == Some(true) {
                res = Some(p);
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let r = res.expect("probe finished");
    println!("probe {}: {}", transport, r);
    // the link connected and carried traffic: ping measured, UDP echo came back
    assert!(
        r["udp_loss"].as_f64().unwrap_or(100.0) < 50.0,
        "udp loss too high: {}",
        r
    );
    // and at least one of download / upload moved real bytes (best-effort for the UDP relays)
    if want_throughput {
        let moved = r["down_mbps"].as_f64().unwrap_or(0.0) > 0.0
            || r["up_mbps"].as_f64().unwrap_or(0.0) > 0.0;
        assert!(moved, "no throughput measured: {}", r);
    }
    e.stop().await;
    x.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn probe_tcpmux() {
    probe_case("tcpmux", 22100).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn probe_quic() {
    probe_case("quic", 22200).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn probe_kcp_obfs() {
    probe_case("kcp", 22300).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn probe_hq() {
    probe_case("hq", 24800).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn probe_h2() {
    probe_case("h2", 24900).await;
}

#[test]
fn obfs_roundtrip() {
    // the obfuscation must survive any payload, hide the original bytes and refuse another secret
    let m = super::salamander::Mask::new("the-token");
    for len in [1usize, 24, 200, 1350] {
        let data: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
        let mut wrapped = vec![];
        m.seal(&data, &mut wrapped);
        assert!(wrapped != data, "wrapped must differ from plaintext");
        assert!(
            wrapped.len() > data.len(),
            "wrapped carries salt + check + pad length"
        );
        let mut other = wrapped.clone();
        assert!(
            super::salamander::Mask::new("another-token")
                .open(&mut other)
                .is_none(),
            "another secret must not open it"
        );
        let (s, e) = m.open(&mut wrapped).expect("unwrap");
        assert_eq!(&wrapped[s..e], &data[..], "obfs must round-trip");
    }
}

// ---------------------------------------------------------------- AmneziaWG tunnel

#[test]
fn awg_params_are_valid() {
    for profile in ["classic", "heavy", "mimic"] {
        for _ in 0..200 {
            let m = super::awg::gen_params(profile);
            let g = |k: &str| m.get(k).unwrap().parse::<u32>().unwrap();
            assert!(g("Jc") >= 4 && g("Jc") <= 12);
            assert!(g("Jmin") < g("Jmax") && g("Jmax") <= 1280);
            assert!(g("S1") != g("S2") && g("S1") + 56 != g("S2"));
            let h = [g("H1"), g("H2"), g("H3"), g("H4")];
            for (i, a) in h.iter().enumerate() {
                assert!(*a >= 5);
                for b in &h[i + 1..] {
                    assert_ne!(a, b);
                }
            }
            assert_eq!(m.contains_key("I1"), profile == "mimic");
        }
    }
}

#[test]
fn awg_keys_are_base64_32_bytes() {
    let (p, q) = super::awg::gen_keypair();
    assert_eq!(p.len(), 44);
    assert_eq!(q.len(), 44);
    assert!(p.ends_with('=') && q.ends_with('='));
    assert_ne!(p, q);
    assert_eq!(super::awg::gen_psk().len(), 44);
    assert_eq!(super::awg::b64(b"Man"), "TWFu");
    assert_eq!(super::awg::b64(b"Ma"), "TWE=");
}

#[test]
fn awg_cidrs_and_config() {
    let c = super::awg::clean_cidrs(&["1.1.1.1, 8.8.0.0/16 bad 300.1.1.1".to_string()]);
    assert_eq!(c, vec!["1.1.1.1/32".to_string(), "8.8.0.0/16".to_string()]);
    let mut s = super::awg::AwgSpec {
        tid: "t".into(),
        iface: "kawgtest".into(),
        role: "entry".into(),
        private: "PRIV".into(),
        peer_pub: "PUB".into(),
        psk: "PSK".into(),
        address: "10.88.1.1/30".into(),
        peer_ip: "10.88.1.2".into(),
        listen: 51900,
        endpoint: "203.0.113.5:51900".into(),
        keepalive: 25,
        mtu: 1380,
        routes: vec!["1.1.1.1/32".into()],
        fwd_tcp: vec!["8443:443".into()],
        ..Default::default()
    };
    s.params = super::awg::gen_params("classic");
    let t = super::awg::render(&s);
    assert!(t.contains("Table = off"));
    assert!(t.contains("Endpoint = 203.0.113.5:51900"));
    assert!(t.contains("AllowedIPs = 10.88.1.2/32, 1.1.1.1/32"));
    assert!(t.contains("--dport 8443 -j DNAT --to-destination 10.88.1.2:443"));
    assert!(t.contains("Jc = "));
    s.role = "exit".into();
    s.address = "10.88.1.2/30".into();
    s.peer_ip = "10.88.1.1".into();
    s.endpoint.clear();
    s.nat_exit = true;
    s.lockdown = true;
    let t = super::awg::render(&s);
    assert!(t.contains("-s 10.88.1.0/30 ! -o %i -j MASQUERADE"));
    assert!(t.contains("--dport 51900 ! -i lo -j DROP"));
    assert!(!t.contains("Endpoint"));
}

/// The live quality check of a running tunnel (`engine::quality_task` → `probe::udp_quality`): on a clean
/// path every packet comes back, quickly and evenly. Game-FEC, the transport the admins use for games.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_quality_through_a_game_tunnel() {
    let (entry, exit) = pair("game", "reverse", 22700, "token-for-tests-0123456789");
    let e = Running::start(entry);
    let x = Running::start(exit);
    assert!(wait_links(&e, 1).await, "no link: {:?}", e.status().error);
    let r = e.quality_now().await.expect("measured");
    println!("live quality: {}", r);
    assert_eq!(r["n"].as_u64(), Some(20));
    assert!(r["loss"].as_f64().unwrap() <= 5.0, "{}", r);
    assert!(
        r["ping"].as_u64().unwrap() < 200 && r["jit"].as_f64().unwrap() < 50.0,
        "{}",
        r
    );
    e.stop().await;
    x.stop().await;
}

#[test]
fn quality_summary_counts_late_packets_as_lost() {
    use super::probe::{summarize, LATE_MS};
    // 20 packets: 2 never came back, 1 came back too late for a game, the rest at 70-80 ms
    let mut got: Vec<Option<u64>> = (0..17)
        .map(|i| Some(if i % 2 == 0 { 70 } else { 80 }))
        .collect();
    got.extend([None, None, Some(LATE_MS + 1)]);
    let r = summarize(&got);
    assert_eq!(r["loss"].as_f64(), Some(15.0));
    assert_eq!(r["jit"].as_f64(), Some(10.0));
    assert_eq!(r["max"].as_u64(), Some(80));
    // the median: 9 at 70 ms, 8 at 80 ms
    assert_eq!(r["ping"].as_u64(), Some(70));
}

/// UDP and TCP lanes (`engine::lane`): with both kinds going, UDP stays on the first half of the links
/// and TCP on the rest; one kind alone, or one link, uses every link; a flow always gets the same link.
#[test]
fn udp_and_tcp_get_their_own_links() {
    use super::engine::lane;
    for len in 2..=16usize {
        let u = len.div_ceil(2);
        for key in 0..64usize {
            assert!(
                lane(len, key, true, true) < u,
                "udp len {} key {}",
                len,
                key
            );
            let t = lane(len, key, false, true);
            assert!(t >= u && t < len, "tcp len {} key {}", len, key);
            assert_eq!(lane(len, key, true, true), lane(len, key, true, true));
            assert_eq!(lane(len, key, true, false), key % len);
        }
        // every link of a lane is used
        let used: std::collections::HashSet<usize> =
            (0..64).map(|k| lane(len, k, true, true)).collect();
        assert_eq!(used.len(), u);
    }
    assert_eq!(lane(1, 7, true, true), 0);
    assert_eq!(lane(1, 7, false, true), 0);
}

/// The datagram lane (`dgram.rs`) of a UDP transport: both ends agree on it for every link, small UDP
/// packets take it and big ones the ordered stream, both come back intact and complete; TCP still works.
async fn lane_check(transport: &str, base: u16) {
    let (entry, exit) = pair(transport, "reverse", base, "token-for-tests-0123456789");
    tcp_echo(base + 2).await;
    udp_echo(base + 4).await;
    let e = Running::start(entry);
    let x = Running::start(exit);
    assert!(
        wait_links(&e, 3).await,
        "{}: no links: {:?}",
        transport,
        e.status().error
    );
    let mut on = false;
    for _ in 0..80 {
        if e.status().lanes == e.status().links
            && x.status().lanes == x.status().links
            && e.status().links == 3
        {
            on = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        on,
        "{}: lanes: entry {} exit {}",
        transport,
        e.status().lanes,
        x.status().lanes
    );
    let u = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    u.connect(("127.0.0.1", base + 3)).await.unwrap();
    let mut b = vec![0u8; 4096];
    // a game-sized packet (lane) and a full-size one (stream), many times each
    for size in [80usize, 1000, 1300] {
        let mut back = 0;
        for i in 0..40u32 {
            let mut p = vec![(i % 251) as u8; size];
            p[..4].copy_from_slice(&i.to_be_bytes());
            u.send(&p).await.unwrap();
            if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(2), u.recv(&mut b)).await {
                assert_eq!(&b[..n], &p[..], "{} size {} packet {}", transport, size, i);
                back += 1;
            }
        }
        assert!(
            back >= 39,
            "{} size {}: {} of 40 came back",
            transport,
            size,
            back
        );
    }
    check_tcp(base + 1, 200_000).await;
    e.stop().await;
    x.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn game_udp_takes_the_datagram_lane() {
    lane_check("game", 22800).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn kcp_udp_takes_the_datagram_lane() {
    lane_check("kcp", 22810).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quic_udp_takes_the_datagram_lane() {
    lane_check("quic", 22820).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hq_udp_takes_the_datagram_lane() {
    lane_check("hq", 22830).await;
}

/// faketcp needs raw sockets (root); skipped without them, like on a developer machine
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn faketcp_udp_takes_the_datagram_lane() {
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("faketcp lane test skipped: needs root");
        return;
    }
    lane_check("faketcp", 22840).await;
}

/// Game-FEC Pro: the datagram lane, UDP of every size and TCP as with any game tunnel
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn game_fec_pro_carries_like_game() {
    let base = 22850;
    let (mut entry, mut exit) = pair("game", "reverse", base, "token-for-tests-0123456789");
    for s in [&mut entry, &mut exit] {
        s.fec = "auto".into();
    }
    tcp_echo(base + 2).await;
    udp_echo(base + 4).await;
    let e = Running::start(entry);
    let x = Running::start(exit);
    assert!(wait_links(&e, 3).await, "no links: {:?}", e.status().error);
    for _ in 0..80 {
        if e.status().lanes == 3 && x.status().lanes == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    check_udp(base + 3).await;
    check_tcp(base + 1, 1_500_000).await;
    e.stop().await;
    x.stop().await;
}

/// 3.85: a stopped tunnel is really gone when `stop` returns: its ports are free at once (a restart binds them) and
/// the other side's links close; the same tunnel started again works
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_tunnel_frees_its_ports_and_leaves_no_link() {
    let base = 22870;
    tcp_echo(base + 2).await;
    udp_echo(base + 4).await;
    let (es, xs) = pair("tcp", "reverse", base, "token-for-tests-0123456789");
    let entry = Running::start(es.clone());
    let exit = Running::start(xs);
    assert!(wait_links(&entry, 1).await && wait_links(&exit, 1).await);
    entry.stop().await;
    // the user port and the tunnel port are free the moment it returns
    drop(
        TcpListener::bind(("127.0.0.1", base + 1))
            .await
            .expect("the user port is still held"),
    );
    drop(
        TcpListener::bind(("0.0.0.0", base))
            .await
            .expect("the tunnel port is still held"),
    );
    let mut gone = false;
    for _ in 0..100 {
        if exit.status().links == 0 {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(gone, "the exit kept a link of a stopped entry");
    let entry = Running::start(es);
    assert!(wait_links(&entry, 1).await, "{:?}", entry.status().error);
    check_tcp(base + 1, 50_000).await;
    entry.stop().await;
    exit.stop().await;
}

#[test]
fn one_listener_per_entry_port_and_ipv6_in_brackets() {
    let p = super::engine::parse_ports(&["8443:443, 8443:22".into(), "22".into(), "20-22".into()]);
    assert_eq!(p, vec![(20, 20), (21, 21), (22, 22), (8443, 443)]);
    assert_eq!(super::engine::host_port("::1", 80), "[::1]:80");
    assert_eq!(super::engine::host_port("[::1]", 80), "[::1]:80");
    assert_eq!(super::engine::host_port("10.0.0.1", 80), "10.0.0.1:80");
}
