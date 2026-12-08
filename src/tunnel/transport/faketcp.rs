//! `faketcp`: UDP traffic inside fake TCP packets (the udp2raw idea), for networks that throttle,
//! cut or suspect UDP — on the wire there is only a normal-looking TCP session on one port.
//!
//! Both ends craft IP/TCP headers by hand over raw sockets (root / CAP_NET_RAW needed, which the
//! tunnel agents have). A fake three-way handshake (SYN, SYN-ACK, ACK) opens a "connection", then
//! every payload travels as a PSH-ACK segment with plausible sequence numbers. The payload itself
//! is masked with the same Salamander-style mask as `hq`/`kcp` (`salamander.rs`), so a DPI box
//! sees a TCP flow carrying random-looking bytes with no fixed pattern.
//!
//! The kernel knows nothing about these packets and would answer them with RST; like udp2raw we
//! drop our own outgoing RSTs for the fake port with one iptables rule (best effort — without it
//! the link still works, the RSTs just leak). KCP then runs over this channel through a private
//! loopback socket, exactly like the `kcp` transport runs over the UDP obfuscation relay.
//!
//! IPv4 only.

use super::link::{Bag, BoxIo, Inbox, Res};
use super::salamander::Mask;
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

/// a client that sent nothing for this long is forgotten
const PEER_IDLE: Duration = Duration::from_secs(90);
/// most clients one server channel serves at the same time
const MAX_PEERS: usize = 512;
/// largest payload in one fake segment (stays under a 1500-byte path MTU with headers)
const MAX_SEG: usize = 1300;

const FLAG_FIN: u8 = 0x01;
const FLAG_SYN: u8 = 0x02;
const FLAG_RST: u8 = 0x04;
const FLAG_PSH: u8 = 0x08;
const FLAG_ACK: u8 = 0x10;

// ------------------------------------------------------------------ packet crafting

fn checksum(data: &[u8]) -> u16 {
    let mut sum = 0u32;
    let mut i = 0;
    while i + 1 < data.len() {
        sum += u16::from_be_bytes([data[i], data[i + 1]]) as u32;
        i += 2;
    }
    if i < data.len() {
        sum += (data[i] as u32) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn tcp_checksum(src: Ipv4Addr, dst: Ipv4Addr, tcp: &[u8]) -> u16 {
    let mut pseudo = Vec::with_capacity(12 + tcp.len() + 1);
    pseudo.extend_from_slice(&src.octets());
    pseudo.extend_from_slice(&dst.octets());
    pseudo.push(0);
    pseudo.push(libc::IPPROTO_TCP as u8);
    pseudo.extend_from_slice(&(tcp.len() as u16).to_be_bytes());
    pseudo.extend_from_slice(tcp);
    checksum(&pseudo)
}

/// Builds one IPv4 + TCP packet. IP total length and checksum are filled by the kernel
/// (IPPROTO_RAW implies IP_HDRINCL); the TCP checksum is ours.
fn build_packet(
    src: SocketAddrV4,
    dst: SocketAddrV4,
    seq: u32,
    ack: u32,
    flags: u8,
    payload: &[u8],
) -> Vec<u8> {
    let mut tcp = Vec::with_capacity(20 + payload.len());
    tcp.extend_from_slice(&src.port().to_be_bytes());
    tcp.extend_from_slice(&dst.port().to_be_bytes());
    tcp.extend_from_slice(&seq.to_be_bytes());
    tcp.extend_from_slice(&ack.to_be_bytes());
    tcp.push(5 << 4); // data offset: 5 x 32 bit
    tcp.push(flags);
    tcp.extend_from_slice(&65535u16.to_be_bytes()); // window
    tcp.extend_from_slice(&[0, 0]); // checksum (filled below)
    tcp.extend_from_slice(&[0, 0]); // urgent
    tcp.extend_from_slice(payload);
    let sum = tcp_checksum(*src.ip(), *dst.ip(), &tcp);
    tcp[16..18].copy_from_slice(&sum.to_be_bytes());
    let mut ip = Vec::with_capacity(20 + tcp.len());
    ip.push(0x45); // v4, 5 x 32 bit header
    ip.push(0); // dscp/ecn
    ip.extend_from_slice(&((20 + tcp.len()) as u16).to_be_bytes());
    ip.extend_from_slice(&rand::random::<u16>().to_be_bytes()); // id
    ip.extend_from_slice(&0x4000u16.to_be_bytes()); // don't fragment
    ip.push(64); // ttl
    ip.push(libc::IPPROTO_TCP as u8);
    ip.extend_from_slice(&[0, 0]); // ip checksum: the kernel fills it
    ip.extend_from_slice(&src.ip().octets());
    ip.extend_from_slice(&dst.ip().octets());
    ip.extend_from_slice(&tcp);
    ip
}

/// (src, dst, seq, ack, flags, payload)
type Packet<'a> = (SocketAddrV4, SocketAddrV4, u32, u32, u8, &'a [u8]);

/// Parses an IPv4 + TCP packet: (src, dst, seq, ack, flags, payload) or None.
fn parse_packet(b: &[u8]) -> Option<Packet<'_>> {
    if b.len() < 40 || b[0] >> 4 != 4 {
        return None;
    }
    let ihl = (b[0] & 0x0f) as usize * 4;
    if ihl < 20 || b.len() < ihl + 20 || b[9] != libc::IPPROTO_TCP as u8 {
        return None;
    }
    let total = u16::from_be_bytes([b[2], b[3]]) as usize;
    if total < ihl + 20 || b.len() < total {
        return None;
    }
    let src = Ipv4Addr::new(b[12], b[13], b[14], b[15]);
    let dst = Ipv4Addr::new(b[16], b[17], b[18], b[19]);
    let t = &b[ihl..total];
    let sport = u16::from_be_bytes([t[0], t[1]]);
    let dport = u16::from_be_bytes([t[2], t[3]]);
    let seq = u32::from_be_bytes([t[4], t[5], t[6], t[7]]);
    let ack = u32::from_be_bytes([t[8], t[9], t[10], t[11]]);
    let off = ((t[12] >> 4) as usize) * 4;
    if off < 20 || t.len() < off {
        return None;
    }
    let flags = t[13];
    Some((
        SocketAddrV4::new(src, sport),
        SocketAddrV4::new(dst, dport),
        seq,
        ack,
        flags,
        &t[off..],
    ))
}

// ------------------------------------------------------------------ raw sockets

struct Raw {
    send_fd: OwnedFd,
    recv: tokio::io::unix::AsyncFd<OwnedFd>,
}

/// A classic BPF program for a raw IPv4 TCP socket: only segments to TCP port `port` are let in (the
/// header length is read from the IP header). Without it the socket got a copy of every TCP packet of the
/// machine, and each was parsed in user space.
fn port_filter(port: u16) -> [libc::sock_filter; 5] {
    const BPF_LD: u16 = 0x00;
    const BPF_LDX: u16 = 0x01;
    const BPF_JMP: u16 = 0x05;
    const BPF_RET: u16 = 0x06;
    const BPF_H: u16 = 0x08;
    const BPF_B: u16 = 0x10;
    const BPF_IND: u16 = 0x40;
    const BPF_MSH: u16 = 0xa0;
    const BPF_JEQ: u16 = 0x10;
    const BPF_K: u16 = 0x00;
    let op = |code: u16, jt: u8, jf: u8, k: u32| libc::sock_filter { code, jt, jf, k };
    [
        // X = 4 * (IP header length)
        op(BPF_LDX | BPF_B | BPF_MSH, 0, 0, 0),
        // A = the TCP destination port
        op(BPF_LD | BPF_H | BPF_IND, 0, 0, 2),
        op(BPF_JMP | BPF_JEQ | BPF_K, 0, 1, port as u32),
        // ours: the whole packet
        op(BPF_RET | BPF_K, 0, 0, 0xFFFF),
        // not ours: nothing of it
        op(BPF_RET | BPF_K, 0, 0, 0),
    ]
}

/// Attaches `port_filter(port)` to `fd`
fn attach_port_filter(fd: RawFd, port: u16) -> std::io::Result<()> {
    let mut prog = port_filter(port);
    let fprog = libc::sock_fprog {
        len: prog.len() as u16,
        filter: prog.as_mut_ptr(),
    };
    // SAFETY: fd is an open socket; fprog points at `prog`, which lives until the call returns (the kernel
    // copies the program)
    let r = unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_ATTACH_FILTER,
            &fprog as *const _ as *const libc::c_void,
            std::mem::size_of::<libc::sock_fprog>() as libc::socklen_t,
        )
    };
    if r < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// The raw sockets of one end, receiving only the TCP segments to `port` (our fake port)
fn raw_pair(port: u16) -> std::io::Result<Raw> {
    // SAFETY: plain libc calls; each returned descriptor is checked and, once valid, immediately moved
    // into an OwnedFd so that it has exactly one owner and is closed on every path (including errors).
    let send_fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_RAW, libc::IPPROTO_RAW) };
    if send_fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let send_fd = unsafe { OwnedFd::from_raw_fd(send_fd) };
    let recv_fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_RAW, libc::IPPROTO_TCP) };
    if recv_fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let recv_fd = unsafe { OwnedFd::from_raw_fd(recv_fd) };
    attach_port_filter(recv_fd.as_raw_fd(), port)?;
    let one: libc::c_int = 1;
    // SAFETY: send_fd is an open socket and `one` outlives the call
    if unsafe {
        libc::setsockopt(
            send_fd.as_raw_fd(),
            libc::IPPROTO_IP,
            libc::IP_HDRINCL,
            &one as *const _ as *const libc::c_void,
            4,
        )
    } < 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let nonblock = |fd: RawFd| -> std::io::Result<()> {
        // SAFETY: fcntl on a descriptor we own
        let fl = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if fl < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    };
    nonblock(send_fd.as_raw_fd())?;
    nonblock(recv_fd.as_raw_fd())?;
    // SAFETY: recv_fd is a valid, open socket owned solely by the OwnedFd handed over here, and
    // OwnedFd::as_raw_fd always returns that same descriptor until the AsyncFd (and so the OwnedFd) drops.
    match unsafe { tokio::io::unix::AsyncFd::register(recv_fd) } {
        Ok(recv) => Ok(Raw { send_fd, recv }),
        Err(e) => Err(e.into_parts().1),
    }
}

impl Raw {
    /// Sends one segment. A full socket buffer (EAGAIN / ENOBUFS) is a lost packet, as on any UDP-like
    /// path (KCP resends): it is not an error that ends the link (the sender task used to stop on it)
    async fn send(&self, dst: SocketAddrV4, pkt: &[u8]) -> std::io::Result<()> {
        // SAFETY: an all-zero sockaddr_in is valid; the fields are set below
        let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        sa.sin_family = libc::AF_INET as libc::sa_family_t;
        sa.sin_port = dst.port().to_be();
        sa.sin_addr = libc::in_addr {
            s_addr: u32::from_be_bytes(dst.ip().octets()).to_be(),
        };
        // SAFETY: send_fd is open, `pkt` and `sa` live through the call and their lengths are given
        let r = unsafe {
            libc::sendto(
                self.send_fd.as_raw_fd(),
                pkt.as_ptr() as *const libc::c_void,
                pkt.len(),
                0,
                &sa as *const _ as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
            )
        };
        if r < 0 {
            let e = std::io::Error::last_os_error();
            if dropped(&e) {
                return Ok(());
            }
            return Err(e);
        }
        Ok(())
    }

    /// The next incoming TCP packet (any port).
    async fn recv(&self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let mut g = self.recv.readable().await?;
            match g.try_io(|fd| {
                let n = unsafe {
                    libc::recv(
                        fd.get_ref().as_raw_fd(),
                        buf.as_mut_ptr() as *mut libc::c_void,
                        buf.len(),
                        0,
                    )
                };
                if n < 0 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(n as usize)
                }
            }) {
                Ok(r) => return r,
                Err(_) => continue,
            }
        }
    }
}

/// a send error that only means "this packet is lost": a full buffer, or a transient ICMP report
fn dropped(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::WouldBlock
        || e.raw_os_error() == Some(libc::ENOBUFS)
        || super::dgram::transient(e)
}

// ------------------------------------------------------------------ iptables (drop our own RSTs)

/// Every rule we add carries this comment plus our process id (`kanki-faketcp-<pid>`), so the
/// rules a killed or crashed process left behind can be found and removed later.
const RULE_TAG: &str = "kanki-faketcp";

/// The rule (chain and match, without -I/-D) that drops our RSTs for `port`.
fn rst_rule(port: u16, pid: u32) -> Vec<String> {
    format!(
        "OUTPUT -p tcp --sport {} --tcp-flags RST RST -m comment --comment {}-{} -j DROP",
        port, RULE_TAG, pid
    )
    .split(' ')
    .map(|x| x.to_string())
    .collect()
}

/// Runs `iptables -w <cmd> <rule>`; the error says why it did not work. `-w` waits for the
/// xtables lock instead of failing when another program holds it.
fn iptables(cmd: &str, rule: &[String]) -> Result<(), String> {
    let mut args: Vec<&str> = vec!["-w", cmd];
    args.extend(rule.iter().map(|x| x.as_str()));
    match super::sys::run("iptables", &args, 20) {
        (true, _) => Ok(()),
        (false, out) => Err(super::sys::last_line(&out).to_string()),
    }
}

/// `iptables -D`, its failure logged (a rule already gone is no failure worth more than a line)
fn delete_rule(rule: &[String]) {
    if let Err(e) = iptables("-D", rule) {
        eprintln!("faketcp: removing an iptables rule: {}", e);
    }
}

/// `iptables -S OUTPUT`, or None when it cannot be read
fn output_rules() -> Option<String> {
    match super::sys::run("iptables", &["-w", "-S", "OUTPUT"], 20) {
        (true, out) => Some(out),
        (false, out) => {
            eprintln!(
                "faketcp: iptables -S OUTPUT: {}",
                super::sys::last_line(&out)
            );
            None
        }
    }
}

/// From an `iptables -S OUTPUT` listing: our tagged rules whose process is gone (as rules for
/// `iptables -D`). Rules of other programs and of running processes are left alone.
fn stale_rules(listing: &str, alive: impl Fn(u32) -> bool) -> Vec<Vec<String>> {
    let mut out = vec![];
    for line in listing.lines() {
        let words: Vec<String> = line
            .split_whitespace()
            .map(|w| w.trim_matches('"').to_string())
            .collect();
        if words.first().map(|w| w.as_str()) != Some("-A") {
            continue;
        }
        let pid = words
            .windows(2)
            .find(|w| w[0] == "--comment")
            .and_then(|w| w[1].strip_prefix(RULE_TAG))
            .and_then(|r| r.strip_prefix('-'))
            .and_then(|p| p.parse::<u32>().ok());
        match pid {
            Some(pid) if !alive(pid) => out.push(words[1..].to_vec()),
            _ => {}
        }
    }
    out
}

/// Whether process `pid` still runs (a process we may not signal still runs).
fn pid_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    // kill(0) is the process group and a negative pid a whole group or every process: never a process id
    // of ours (a tag with such a number is not ours to keep)
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    // SAFETY: signal 0 only checks that the process exists
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

static PURGE: std::sync::Once = std::sync::Once::new();
/// set once this process added a rule
static ADDED_ANY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// On SIGTERM (systemd stop, update): remove this process's own rules, since `Drop` does not run.
pub fn remove_own_rules() {
    if !ADDED_ANY.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Some(listing) = output_rules() else {
        return;
    };
    let me = std::process::id();
    for rule in stale_rules(&listing, |p| p != me) {
        delete_rule(&rule);
    }
}

/// Removes the rules of earlier processes: SIGTERM or a crash skips `Drop`, and the random client
/// ports would pile up over restarts and updates. Runs once per process, before our first rule.
fn purge_stale() {
    let Some(listing) = output_rules() else {
        return;
    };
    for rule in stale_rules(&listing, pid_alive) {
        delete_rule(&rule);
    }
}

/// Keeps the kernel's RSTs for the fake port from reaching the peer. Best effort: without this
/// the link still works (both ends ignore RSTs), but the RSTs are a tell. The rule is removed on
/// drop.
pub struct RstGuard {
    rule: Vec<String>,
    added: bool,
}

impl RstGuard {
    /// Adds the rule on a blocking thread (iptables waits for its lock: not on the async workers)
    async fn add_async(port: u16) -> Res<RstGuard> {
        Ok(tokio::task::spawn_blocking(move || RstGuard::add(port)).await?)
    }

    fn add(port: u16) -> RstGuard {
        PURGE.call_once(purge_stale);
        let rule = rst_rule(port, std::process::id());
        // always our own copy, even when an equal rule is there (the same tunnel being restarted):
        // each guard deletes exactly one, so an old guard can never take the new one's rule
        let added = match iptables("-I", &rule) {
            Ok(()) => {
                ADDED_ANY.store(true, std::sync::atomic::Ordering::Relaxed);
                true
            }
            Err(e) => {
                eprintln!("faketcp: cannot add the iptables rule that hides our RSTs on port {} ({}); the link still works, but the RSTs are visible. It needs root, or CAP_NET_ADMIN and CAP_NET_RAW", port, e);
                false
            }
        };
        RstGuard { rule, added }
    }
}

impl Drop for RstGuard {
    fn drop(&mut self) {
        if !self.added {
            return;
        }
        let rule = std::mem::take(&mut self.rule);
        // a link that ends inside the runtime must not wait for iptables on an async worker
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => {
                rt.spawn_blocking(move || delete_rule(&rule));
            }
            Err(_) => delete_rule(&rule),
        }
    }
}

// ------------------------------------------------------------------ client

/// Client side of a fake-TCP channel: a private loopback UDP socket for KCP, carried to the
/// server in fake TCP segments.
pub struct FtClient {
    pub local: SocketAddr,
    /// the datagram lane of this link (`dgram.rs`)
    pub port: Arc<super::dgram::Port>,
    tasks: Vec<JoinHandle<()>>,
    _rst: RstGuard,
    /// a real TCP socket bound to our fake port: no other program gets the port while the link lives
    _hold: tokio::net::TcpSocket,
}

impl Drop for FtClient {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

/// One established fake connection: sequence numbers and the server address. The two numbers are atomics:
/// the sending task moves `seq` and the receiving task `ack` (3.85: the sender copied the whole state and wrote
/// it back after its send, undoing an `ack` the receiver had moved meanwhile)
struct FtConn {
    server: SocketAddrV4,
    me: SocketAddrV4,
    /// our next sequence number
    seq: AtomicU32,
    /// the server's next sequence number (what we acknowledge)
    ack: AtomicU32,
}

impl FtConn {
    /// the numbers of the next segment of `len` bytes: (seq, ack); `seq` moves past it
    fn next(&self, len: usize) -> (u32, u32) {
        let sq = self.seq.fetch_add(len as u32, Ordering::Relaxed);
        (sq, self.ack.load(Ordering::Relaxed))
    }
}

/// A SYN-ACK answers our SYN only when it acknowledges our first sequence number
fn answers_syn(flags: u8, ack: u32, iss: u32) -> bool {
    flags & (FLAG_SYN | FLAG_ACK) == (FLAG_SYN | FLAG_ACK) && ack == iss.wrapping_add(1)
}

/// Whether a segment from `src` to `dst` belongs to our link: from the server, to our fake port.
/// The raw socket sees every TCP packet of the machine, also those of the tunnel's other links.
fn for_link(src: SocketAddrV4, dst: SocketAddrV4, server: SocketAddrV4, my_port: u16) -> bool {
    src == server && dst.port() == my_port
}

/// Connects to the `faketcp` server at `remote` (host:port) and returns the loopback address KCP
/// should dial. The fake handshake is retried a few times.
pub async fn client(remote: SocketAddr, token: &str) -> Res<FtClient> {
    let SocketAddr::V4(server) = remote else {
        return Err("faketcp needs an IPv4 address for the other side".into());
    };
    let mask = Arc::new(Mask::new(token));
    let my_ip = {
        // which local address would reach the server: ask the routing table via a UDP socket
        let probe = UdpSocket::bind("0.0.0.0:0").await?;
        probe.connect(server).await?;
        match probe.local_addr()? {
            SocketAddr::V4(a) => *a.ip(),
            _ => return Err("the route to the server is not IPv4".into()),
        }
    };
    // our fake source port, fixed for the life of this link: a free one the kernel picks, held by a real
    // (never connected) socket so no other program takes it meanwhile (a random number could be in use)
    let hold = tokio::net::TcpSocket::new_v4()?;
    hold.bind(SocketAddr::V4(SocketAddrV4::new(my_ip, 0)))?;
    let my_port = hold.local_addr()?.port();
    let raw = Arc::new(raw_pair(my_port).map_err(|e| {
        format!(
            "raw sockets failed (faketcp needs root or CAP_NET_RAW): {}",
            e
        )
    })?);
    let me = SocketAddrV4::new(my_ip, my_port);
    // the rule goes in before the SYN: otherwise our kernel answers the SYN-ACK with a RST
    let rst = RstGuard::add_async(my_port).await?;
    // fake three-way handshake
    let iss = rand::random::<u32>();
    let mut conn: Option<FtConn> = None;
    for _ in 0..4 {
        let syn = build_packet(me, server, iss, 0, FLAG_SYN, &[]);
        raw.send(server, &syn).await?;
        let t0 = Instant::now();
        let mut buf = vec![0u8; 65535];
        while t0.elapsed() < Duration::from_secs(4) {
            let n = match tokio::time::timeout(Duration::from_millis(500), raw.recv(&mut buf)).await
            {
                Ok(Ok(n)) => n,
                Ok(Err(e)) => {
                    if !dropped(&e) {
                        return Err(format!("faketcp: raw socket: {}", e).into());
                    }
                    continue;
                }
                Err(_) => continue,
            };
            let Some((src, dst, seq, ack, flags, _pl)) = parse_packet(&buf[..n]) else {
                continue;
            };
            // a RST is not the answer either: the server's kernel sends one when its rule is missing
            if !for_link(src, dst, server, my_port) || flags & FLAG_RST != 0 {
                continue;
            }
            // 3.85: only a SYN-ACK of our SYN (one that acknowledges our first number) opens the link
            if answers_syn(flags, ack, iss) {
                let c = FtConn {
                    server,
                    me,
                    seq: AtomicU32::new(iss.wrapping_add(1)),
                    ack: AtomicU32::new(seq.wrapping_add(1)),
                };
                let (sq, ak) = c.next(0);
                let ackp = build_packet(me, server, sq, ak, FLAG_ACK, &[]);
                raw.send(server, &ackp).await?;
                conn = Some(c);
                break;
            }
        }
        if conn.is_some() {
            break;
        }
    }
    let Some(conn) = conn else {
        return Err(
            "faketcp handshake failed (is the port open, and does the server run faketcp?)".into(),
        );
    };

    let inner = Arc::new(UdpSocket::bind("127.0.0.1:0").await?);
    let local = inner.local_addr()?;
    let kcp_addr: Arc<Mutex<Option<SocketAddr>>> = Arc::new(Mutex::new(None));
    let state = Arc::new(conn);

    // KCP -> mask -> fake TCP segment
    let (inner1, raw1, mask1, ka1, st1) = (
        inner.clone(),
        raw.clone(),
        mask.clone(),
        kcp_addr.clone(),
        state.clone(),
    );
    let (port, lane) = super::dgram::Port::pair_twice(super::dgram::MAX_WIRE);
    let super::dgram::RelayEnd {
        out: mut lane_out,
        inbox: lane_in,
    } = lane;
    let out_task = tokio::spawn(async move {
        let mut a = vec![0u8; 65535];
        let mut w: Vec<u8> = Vec::with_capacity(2048);
        loop {
            // KCP, or a datagram-lane payload (always under MAX_SEG: one segment)
            let n = tokio::select! {
                r = inner1.recv_from(&mut a) => {
                    let (n, from) = match r {
                        Ok(x) => x,
                        Err(e) if super::dgram::transient(&e) => continue,
                        Err(e) => {
                            eprintln!("faketcp: local KCP socket: {}", e);
                            break;
                        }
                    };
                    *ka1.lock().unwrap_or_else(|e| e.into_inner()) = Some(from);
                    n
                }
                Some(d) = lane_out.recv() => {
                    a[..d.len()].copy_from_slice(&d);
                    d.len()
                }
            };
            let mut off = 0;
            while off < n {
                let take = (n - off).min(MAX_SEG);
                w.clear();
                mask1.seal(&a[off..off + take], &mut w);
                let (sq, ak) = st1.next(w.len());
                let pkt = build_packet(st1.me, st1.server, sq, ak, FLAG_PSH | FLAG_ACK, &w);
                if let Err(e) = raw1.send(st1.server, &pkt).await {
                    eprintln!("faketcp: sending to the server: {}", e);
                    return;
                }
                off += take;
            }
        }
    });
    // fake TCP segment -> unmask -> KCP
    let in_task = tokio::spawn(async move {
        let mut b = vec![0u8; 65535];
        loop {
            let n = match raw.recv(&mut b).await {
                Ok(n) => n,
                Err(e) => {
                    if !dropped(&e) {
                        eprintln!("faketcp: raw socket: {}", e);
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    continue;
                }
            };
            let Some((src, dst, seq, _ack, flags, pl)) = parse_packet(&b[..n]) else {
                continue;
            };
            if !for_link(src, dst, server, my_port) || pl.is_empty() {
                continue;
            }
            if flags & (FLAG_RST | FLAG_FIN) != 0 {
                continue;
            }
            let mut p = pl.to_vec();
            let Some((s, e)) = mask.open(&mut p) else {
                continue;
            };
            // acknowledge only segments that really are ours
            state
                .ack
                .store(seq.wrapping_add(pl.len() as u32), Ordering::Relaxed);
            let dst = *kcp_addr.lock().unwrap_or_else(|e| e.into_inner());
            let pkt = p[s..e].to_vec();
            if super::dgram::looks_like(&pkt) || dst.is_some() {
                super::dgram::deliver("faketcp", pkt, &lane_in, &inner, dst).await;
            }
        }
    });
    Ok(FtClient {
        local,
        port,
        tasks: vec![out_task, in_task],
        _rst: rst,
        _hold: hold,
    })
}

// ------------------------------------------------------------------ server

/// One fake connection as the server keeps it: its loopback socket toward KCP, the pump that
/// carries KCP's answers back, and the fake sequence numbers.
struct FtPeer {
    sock: Arc<UdpSocket>,
    last: Instant,
    pump: JoinHandle<()>,
    /// the client's next sequence number (what we acknowledge)
    ack: Arc<AtomicU32>,
    /// where this client's datagram-lane payloads go (its link's session)
    lane_in: tokio::sync::mpsc::Sender<Vec<u8>>,
}

/// The datagram lane of each client, by the address the KCP listener sees it from
type Ports = Arc<Mutex<HashMap<SocketAddr, Arc<super::dgram::Port>>>>;

/// Server side of the fake-TCP channel: owns the raw sockets, unwraps segments and relays the
/// payloads between the clients and the local KCP listener.
pub struct ServerFt {
    tasks: Vec<JoinHandle<()>>,
    peers: Arc<Mutex<HashMap<SocketAddrV4, FtPeer>>>,
    ports: Ports,
    _rst: RstGuard,
}

impl Drop for ServerFt {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
        for (_, p) in self.peers.lock().unwrap_or_else(|e| e.into_inner()).drain() {
            p.pump.abort();
        }
    }
}

/// Client-bound pump: KCP -> mask -> fake TCP segment, for one client.
#[allow(clippy::too_many_arguments)] // one call site; a struct for it buys nothing
async fn ft_pump(
    sock: Arc<UdpSocket>,
    raw: Arc<Raw>,
    mask: Arc<Mask>,
    cli: SocketAddrV4,
    srv: SocketAddrV4,
    seq: u32,
    ack: Arc<AtomicU32>,
    mut lane_out: tokio::sync::mpsc::Receiver<Vec<u8>>,
) {
    let seq = AtomicU32::new(seq);
    let mut b = vec![0u8; 65535];
    let mut w: Vec<u8> = Vec::with_capacity(2048);
    loop {
        // KCP, or a datagram-lane payload (always under MAX_SEG: one segment)
        let n = tokio::select! {
            r = sock.recv(&mut b) => match r {
                Ok(n) => n,
                Err(e) if super::dgram::transient(&e) => continue,
                Err(e) => {
                    eprintln!("faketcp: local KCP socket: {}", e);
                    break;
                }
            },
            Some(d) = lane_out.recv() => {
                b[..d.len()].copy_from_slice(&d);
                d.len()
            }
        };
        let mut off = 0;
        while off < n {
            let take = (n - off).min(MAX_SEG);
            w.clear();
            mask.seal(&b[off..off + take], &mut w);
            let sq = seq.fetch_add(w.len() as u32, Ordering::Relaxed);
            let ak = ack.load(Ordering::Relaxed);
            let pkt = build_packet(srv, cli, sq, ak, FLAG_PSH | FLAG_ACK, &w);
            if let Err(e) = raw.send(cli, &pkt).await {
                eprintln!("faketcp: sending to a client: {}", e);
                return;
            }
            off += take;
        }
    }
}

/// The SYN-ACK from `srv` answering a SYN from `cli` with sequence number `seq`; `iss` is our
/// first sequence number. Nothing is kept: the client's first data segment brings `iss + 1` back
/// in its ack field.
fn syn_ack(srv: SocketAddrV4, cli: SocketAddrV4, seq: u32, iss: u32) -> Vec<u8> {
    build_packet(srv, cli, iss, seq.wrapping_add(1), FLAG_SYN | FLAG_ACK, &[])
}

/// Listens for fake-TCP clients on TCP port `port` and relays them to the KCP listener at
/// `kcp_local`.
pub async fn server(port: u16, token: &str, kcp_local: SocketAddr) -> Res<ServerFt> {
    let raw = Arc::new(raw_pair(port).map_err(|e| {
        format!(
            "raw sockets failed (faketcp needs root or CAP_NET_RAW): {}",
            e
        )
    })?);
    let mask = Arc::new(Mask::new(token));
    let rst = RstGuard::add_async(port).await?;
    let peers: Arc<Mutex<HashMap<SocketAddrV4, FtPeer>>> = Arc::new(Mutex::new(HashMap::new()));
    let ports: Ports = Arc::new(Mutex::new(HashMap::new()));

    let (raw1, mask1, peers1, ports1) = (raw.clone(), mask.clone(), peers.clone(), ports.clone());
    let main = tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let n = match raw1.recv(&mut buf).await {
                Ok(n) => n,
                Err(e) => {
                    if !dropped(&e) {
                        eprintln!("faketcp: raw socket: {}", e);
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    continue;
                }
            };
            let Some((src, dst, seq, ack, flags, pl)) = parse_packet(&buf[..n]) else {
                continue;
            };
            if dst.port() != port {
                continue;
            }
            // a new fake connection: answer it without keeping anything, so spoofed SYNs cost
            // nothing; the client becomes a peer with its first segment that unmasks
            if flags & FLAG_SYN != 0 && flags & FLAG_ACK == 0 {
                if let Err(e) = raw1
                    .send(src, &syn_ack(dst, src, seq, rand::random()))
                    .await
                {
                    eprintln!("faketcp: answering a SYN: {}", e);
                }
                continue;
            }
            // like udp2raw, RST and FIN are ignored: anyone can forge them, and the client's kernel
            // may send RSTs too. A client that is gone is forgotten by the idle timeout.
            if flags & (FLAG_RST | FLAG_FIN) != 0 || pl.is_empty() {
                continue;
            }
            let mut plv = pl.to_vec();
            let Some((s, e)) = mask1.open(&mut plv) else {
                continue;
            };
            let next_ack = seq.wrapping_add(pl.len() as u32);
            let known = match peers1
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(&src)
            {
                Some(p) => {
                    p.last = Instant::now();
                    p.ack.store(next_ack, Ordering::Relaxed);
                    Some((p.sock.clone(), p.lane_in.clone()))
                }
                None => None,
            };
            let (sock, lane_in) = match known {
                Some(x) => x,
                None => {
                    if peers1.lock().unwrap_or_else(|e| e.into_inner()).len() >= MAX_PEERS {
                        continue;
                    }
                    let sock = match UdpSocket::bind("127.0.0.1:0").await {
                        Ok(s) => s,
                        Err(e) => {
                            eprintln!("faketcp: a loopback socket for a client: {}", e);
                            continue;
                        }
                    };
                    if let Err(e) = sock.connect(kcp_local).await {
                        eprintln!("faketcp: connecting to the KCP listener: {}", e);
                        continue;
                    }
                    let local = match sock.local_addr() {
                        Ok(a) => a,
                        Err(e) => {
                            eprintln!("faketcp: a loopback socket for a client: {}", e);
                            continue;
                        }
                    };
                    let sock = Arc::new(sock);
                    // our sequence numbers go on from what the client acknowledges (our iss + 1)
                    let sq = ack;
                    let ak = Arc::new(AtomicU32::new(next_ack));
                    let (lport, lane) = super::dgram::Port::pair_twice(super::dgram::MAX_WIRE);
                    ports1
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(local, lport);
                    let pump = tokio::spawn(ft_pump(
                        sock.clone(),
                        raw1.clone(),
                        mask1.clone(),
                        src,
                        SocketAddrV4::new(*dst.ip(), port),
                        sq,
                        ak.clone(),
                        lane.out,
                    ));
                    peers1.lock().unwrap_or_else(|e| e.into_inner()).insert(
                        src,
                        FtPeer {
                            sock: sock.clone(),
                            last: Instant::now(),
                            pump,
                            ack: ak,
                            lane_in: lane.inbox.clone(),
                        },
                    );
                    (sock, lane.inbox)
                }
            };
            super::dgram::deliver("faketcp", plv[s..e].to_vec(), &lane_in, &sock, None).await;
        }
    });

    // forget clients that went quiet (and clients whose pump died)
    let (peers2, ports2) = (peers.clone(), ports.clone());
    let reaper = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            let mut gone = vec![];
            {
                let mut g = peers2.lock().unwrap_or_else(|e| e.into_inner());
                g.retain(|_, p| {
                    let keep = !p.pump.is_finished() && p.last.elapsed() < PEER_IDLE;
                    if !keep {
                        p.pump.abort();
                        if let Ok(a) = p.sock.local_addr() {
                            gone.push(a);
                        }
                    }
                    keep
                });
            }
            let mut pm = ports2.lock().unwrap_or_else(|e| e.into_inner());
            for a in gone {
                pm.remove(&a);
            }
        }
    });

    Ok(ServerFt {
        tasks: vec![main, reaper],
        peers,
        ports,
        _rst: rst,
    })
}

// ------------------------------------------------------------------ engine glue

fn ft_kcp_config() -> tokio_kcp::KcpConfig {
    tokio_kcp::KcpConfig {
        stream: true,
        nodelay: tokio_kcp::KcpNoDelayConfig::fastest(),
        // the fake TCP headers (40 bytes) plus the mask head and padding must fit the wire budget
        mtu: 1150,
        wnd_size: (1024, 1024),
        session_expire: Duration::from_secs(45),
        ..Default::default()
    }
}

/// Starts a `faketcp` listener: KCP on a private loopback socket, the fake-TCP channel on the
/// public TCP port.
pub async fn serve_faketcp(
    port: u16,
    token: &str,
    out: Inbox,
    sem: Arc<tokio::sync::Semaphore>,
) -> Res<Bag> {
    let mut inner = tokio_kcp::KcpListener::bind(ft_kcp_config(), "127.0.0.1:0").await?;
    let local = inner.local_addr()?;
    let relay = server(port, token, local).await?;
    let task = tokio::spawn(async move {
        let ports = relay.ports.clone();
        let _relay = relay;
        loop {
            let (stream, from) = match inner.accept().await {
                Ok(x) => x,
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }
            };
            let Ok(permit) = sem.clone().try_acquire_owned() else {
                drop(stream);
                continue;
            };
            let io: BoxIo = Box::new(super::quic::KcpHeld {
                stream,
                _permit: permit,
            });
            let raw = match ports
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&from)
            {
                Some(p) => super::link::Raw::Dg(io, p),
                None => super::link::Raw::Stream(io),
            };
            if out.send((raw, "faketcp".to_string())).await.is_err() {
                break;
            }
        }
    });
    Ok(Bag {
        tasks: vec![task],
        endpoints: vec![],
    })
}

/// Dials a `faketcp` server through the fake-TCP channel (with its datagram lane).
pub async fn dial_faketcp(remote: &str, token: &str) -> Res<super::link::Raw> {
    // fake TCP is IPv4 only: the first IPv4 address of the name, looked up in at most 5 s
    let addr: SocketAddr =
        tokio::time::timeout(Duration::from_secs(5), tokio::net::lookup_host(remote))
            .await
            .map_err(|_| "looking up the tunnel address timed out")??
            .find(|a| a.is_ipv4())
            .ok_or("the tunnel address has no IPv4 address (faketcp needs one)")?;
    let relay = client(addr, token).await?;
    let stream = tokio::time::timeout(
        Duration::from_secs(12),
        tokio_kcp::KcpStream::connect(&ft_kcp_config(), relay.local),
    )
    .await
    .map_err(|_| "faketcp connect timeout")??;
    let port = relay.port.clone();
    Ok(super::link::Raw::Dg(
        Box::new(FtIo {
            stream,
            _relay: relay,
        }),
        port,
    ))
}

/// A KCP stream that also owns its fake-TCP relay.
pub struct FtIo {
    stream: tokio_kcp::KcpStream,
    _relay: FtClient,
}

impl tokio::io::AsyncRead for FtIo {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        tokio::io::AsyncRead::poll_read(std::pin::Pin::new(&mut self.stream), cx, buf)
    }
}
impl tokio::io::AsyncWrite for FtIo {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        tokio::io::AsyncWrite::poll_write(std::pin::Pin::new(&mut self.stream), cx, buf)
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        tokio::io::AsyncWrite::poll_flush(std::pin::Pin::new(&mut self.stream), cx)
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        tokio::io::AsyncWrite::poll_shutdown(std::pin::Pin::new(&mut self.stream), cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(s: &str) -> SocketAddrV4 {
        s.parse().unwrap()
    }

    #[test]
    fn packet_roundtrip_and_checksum() {
        let (a, b) = (addr("10.0.0.1:20001"), addr("10.0.0.2:443"));
        let pkt = build_packet(a, b, 7, 9, FLAG_PSH | FLAG_ACK, b"hello");
        let (src, dst, seq, ack, flags, pl) = parse_packet(&pkt).unwrap();
        assert_eq!(
            (src, dst, seq, ack, flags, pl),
            (a, b, 7, 9, FLAG_PSH | FLAG_ACK, &b"hello"[..])
        );
        // a correct TCP checksum sums to zero over the pseudo header
        assert_eq!(tcp_checksum(*a.ip(), *b.ip(), &pkt[20..]), 0);
    }

    #[test]
    fn syn_ack_is_built_from_the_syn_alone() {
        let (srv, cli) = (addr("10.0.0.2:443"), addr("10.0.0.1:20001"));
        let pkt = syn_ack(srv, cli, u32::MAX, 1000);
        let (src, dst, seq, ack, flags, pl) = parse_packet(&pkt).unwrap();
        assert_eq!((src, dst), (srv, cli));
        assert_eq!(seq, 1000);
        // the client's sequence number + 1, wrapping
        assert_eq!(ack, 0);
        assert_eq!(flags, FLAG_SYN | FLAG_ACK);
        assert!(pl.is_empty());
    }

    #[test]
    fn link_filter_wants_server_and_our_port() {
        let (srv, me) = (addr("10.0.0.2:443"), 20001);
        assert!(for_link(srv, addr("10.0.0.1:20001"), srv, me));
        // another link of the same tunnel: same server, other port
        assert!(!for_link(srv, addr("10.0.0.1:20002"), srv, me));
        assert!(!for_link(
            addr("10.0.0.3:443"),
            addr("10.0.0.1:20001"),
            srv,
            me
        ));
        assert!(!for_link(
            addr("10.0.0.2:444"),
            addr("10.0.0.1:20001"),
            srv,
            me
        ));
    }

    #[test]
    fn rule_is_tagged_with_port_and_pid() {
        let r = rst_rule(20001, 42).join(" ");
        assert_eq!(r, "OUTPUT -p tcp --sport 20001 --tcp-flags RST RST -m comment --comment kanki-faketcp-42 -j DROP");
    }

    #[test]
    fn purge_takes_only_our_rules_of_dead_processes() {
        let listing = "-P OUTPUT ACCEPT\n\
            -A OUTPUT -p tcp -m tcp --sport 20001 --tcp-flags RST RST -m comment --comment kanki-faketcp-100 -j DROP\n\
            -A OUTPUT -p tcp -m tcp --sport 20002 --tcp-flags RST RST -m comment --comment kanki-faketcp-200 -j DROP\n\
            -A OUTPUT -p tcp -m tcp --sport 20003 --tcp-flags RST RST -m comment --comment \"kanki-faketcp-300\" -j DROP\n\
            -A OUTPUT -p tcp -m tcp --sport 22 -m comment --comment ssh -j ACCEPT\n\
            -A OUTPUT -p tcp -m comment --comment kanki-faketcp-x -j DROP\n\
            -A OUTPUT -p tcp -m tcp --sport 9 --tcp-flags RST RST -j DROP\n";
        let stale = stale_rules(listing, |pid| pid == 200);
        assert_eq!(stale.len(), 2);
        assert_eq!(stale[0].join(" "), "OUTPUT -p tcp -m tcp --sport 20001 --tcp-flags RST RST -m comment --comment kanki-faketcp-100 -j DROP");
        assert_eq!(stale[1][stale[1].len() - 3], "kanki-faketcp-300");
    }

    #[test]
    fn our_own_process_is_alive() {
        assert!(pid_alive(std::process::id()));
        // 3.85: 0 and numbers past i32 are process groups for kill(), never one of our processes
        assert!(!pid_alive(0));
        assert!(!pid_alive(u32::MAX));
        assert!(!pid_alive(i32::MAX as u32 + 1));
    }

    /// 3.85: only a SYN-ACK that acknowledges our SYN opens the link (a forged one with any number did)
    #[test]
    fn only_the_answer_to_our_syn_counts() {
        let iss = u32::MAX;
        assert!(answers_syn(FLAG_SYN | FLAG_ACK, 0, iss));
        assert!(!answers_syn(FLAG_SYN | FLAG_ACK, 1, iss));
        assert!(!answers_syn(FLAG_SYN, 0, iss));
        assert!(!answers_syn(FLAG_ACK, 0, iss));
    }

    /// 3.85: the sender and the receiver move their own numbers: no acknowledgement is undone by a send, and
    /// every byte sent moves the sequence number once
    #[test]
    fn sending_never_undoes_an_acknowledgement() {
        let c = Arc::new(FtConn {
            server: addr("10.0.0.2:443"),
            me: addr("10.0.0.1:20001"),
            seq: AtomicU32::new(0),
            ack: AtomicU32::new(0),
        });
        let rx = {
            let c = c.clone();
            std::thread::spawn(move || {
                for i in 1..=100_000u32 {
                    c.ack.store(i, Ordering::Relaxed);
                }
            })
        };
        let tx: Vec<_> = (0..4)
            .map(|_| {
                let c = c.clone();
                std::thread::spawn(move || {
                    for _ in 0..10_000 {
                        c.next(7);
                    }
                })
            })
            .collect();
        for t in tx {
            t.join().expect("sender");
        }
        rx.join().expect("receiver");
        assert_eq!(c.seq.load(Ordering::Relaxed), 4 * 10_000 * 7);
        assert_eq!(
            c.ack.load(Ordering::Relaxed),
            100_000,
            "the last acknowledgement stays"
        );
    }

    #[test]
    fn a_full_buffer_is_a_lost_packet() {
        assert!(dropped(&std::io::Error::from_raw_os_error(libc::ENOBUFS)));
        assert!(dropped(&std::io::Error::from(
            std::io::ErrorKind::WouldBlock
        )));
        assert!(!dropped(&std::io::Error::from_raw_os_error(libc::EBADF)));
    }

    /// 3.85: the raw socket of a link gets only the segments to its own port (it got every TCP packet of the
    /// machine). Needs raw sockets (root): the agent runs as root; CI runs it as root on its own
    #[tokio::test]
    #[ignore = "needs raw sockets (root): CI runs it with sudo"]
    async fn the_raw_socket_sees_only_its_port() {
        let ours = 40000 + (rand::random::<u16>() % 1000);
        let other = ours + 1000;
        let raw = raw_pair(ours).expect("raw sockets (this test needs root)");
        let from = addr("127.0.0.1:1111");
        for (port, body) in [(other, &b"not-ours"[..]), (ours, &b"ours"[..])] {
            let to = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
            raw.send(to, &build_packet(from, to, 1, 1, FLAG_PSH | FLAG_ACK, body))
                .await
                .expect("send");
        }
        let mut b = vec![0u8; 65535];
        let n = tokio::time::timeout(Duration::from_secs(2), raw.recv(&mut b))
            .await
            .expect("a packet")
            .expect("recv");
        let (_, dst, _, _, _, pl) = parse_packet(&b[..n]).expect("tcp");
        assert_eq!(
            (dst.port(), pl),
            (ours, &b"ours"[..]),
            "the first packet seen is the one to our port"
        );
        // nothing else comes (the kernel's RST for the other port goes to port 1111)
        assert!(
            tokio::time::timeout(Duration::from_millis(300), raw.recv(&mut b))
                .await
                .is_err()
        );
    }
}
