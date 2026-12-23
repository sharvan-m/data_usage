//! The recorder: a small copy of this app without a window. Linux only counts bytes since an adapter was
//! started, so this adds them up for each network, hour and app while it runs. It needs no special rights.
use crate::os;
use crate::data::{Bytes, Snapshot};
use crate::history::History;
use crate::settings::Settings;
use crate::{date, ui::Ui};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop(_: i32) { STOP.store(true, Relaxed) }

/// One open connection. The cookie never repeats, unlike ports.
#[derive(Debug, PartialEq)]
struct Socket { cookie: u64, inode: u32, bytes: Bytes }

fn u32_at(b: &[u8], i: usize) -> u32 { b.get(i..i + 4).map_or(0, |x| u32::from_ne_bytes(x.try_into().unwrap())) }
fn u64_at(b: &[u8], i: usize) -> u64 { b.get(i..i + 8).map_or(0, |x| u64::from_ne_bytes(x.try_into().unwrap())) }
fn u16_at(b: &[u8], i: usize) -> usize { b.get(i..i + 2).map_or(0, |x| u16::from_ne_bytes(x.try_into().unwrap()) as usize) }

/// Connections that stay inside this PC.
fn inside(family: u8, a: &[u8]) -> bool {
    match family { 2 => a[0] == 127 || a[..4] == [0; 4], _ => a[..15] == [0; 15] && a[15] <= 1 || a[..12] == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255] && a[12] == 127 }
}

/// Reads one answer of the kernel's "sock_diag". False when it was the last one.
fn parse(mut b: &[u8], out: &mut Vec<Socket>) -> bool {
    while b.len() >= 16 {
        let (len, kind) = (u32_at(b, 0) as usize, u16_at(b, 4));
        if kind == 3 || kind == 2 || len < 16 || len > b.len() { return false }
        let m = &b[16..len];
        if m.len() >= 72 && !inside(m[0], &m[24..40]) {
            let mut at = 72;
            while at + 4 <= m.len() {
                let (n, t) = (u16_at(m, at), u16_at(m, at + 2));
                if n < 4 || at + n > m.len() { break }
                // tcp_info: bytes the other side confirmed at 120, bytes received at 128.
                if t == 2 && n >= 4 + 136 { out.push(Socket { cookie: u64_at(m, 44), inode: u32_at(m, 68), bytes: (u64_at(m, at + 4 + 128), u64_at(m, at + 4 + 120)) }) }
                at += n.div_ceil(4) * 4;
            }
        }
        b = &b[(len.div_ceil(4) * 4).min(b.len())..];
    }
    true
}

fn sockets() -> Vec<Socket> {
    let mut out = Vec::new();
    unsafe {
        let s = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, 4); // NETLINK_SOCK_DIAG
        if s < 0 { return out }
        let wait = libc::timeval { tv_sec: 1, tv_usec: 0 };
        libc::setsockopt(s, libc::SOL_SOCKET, libc::SO_RCVTIMEO, &wait as *const _ as _, size_of::<libc::timeval>() as _);
        for family in [2u8, 10] {
            let mut q = [0u8; 72];
            q[..4].copy_from_slice(&72u32.to_ne_bytes());
            q[4..6].copy_from_slice(&20u16.to_ne_bytes());
            q[6..8].copy_from_slice(&0x301u16.to_ne_bytes()); // a request for everything
            (q[16], q[17], q[18]) = (family, 6, 2); // TCP, with its counters
            q[20..24].copy_from_slice(&(!(1u32 << 10)).to_ne_bytes()); // but not what only waits for calls
            if libc::send(s, q.as_ptr() as _, q.len(), 0) != q.len() as isize { continue }
            let mut buf = vec![0u8; 65536];
            loop {
                let n = libc::recv(s, buf.as_mut_ptr() as _, buf.len(), 0);
                if n <= 0 || !parse(&buf[..n as usize], &mut out) { break }
            }
        }
        libc::close(s);
    }
    out
}

/// The kernel's announcements of closing connections, with their final counts. Without them, whatever a
/// connection moved after the last look would have no owner.
struct Closing(i32);
impl Closing {
    fn new() -> Self {
        unsafe {
            let s = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, 4);
            if s < 0 { return Self(-1) }
            let room = 1i32 << 20;
            libc::setsockopt(s, libc::SOL_SOCKET, libc::SO_RCVBUF, &room as *const _ as _, 4);
            let mut a: libc::sockaddr_nl = std::mem::zeroed();
            a.nl_family = libc::AF_NETLINK as _;
            a.nl_groups = 1 | 4; // closing TCP connections, over IPv4 and IPv6
            if libc::bind(s, &a as *const _ as _, size_of::<libc::sockaddr_nl>() as _) != 0 { libc::close(s); return Self(-1) }
            Self(s)
        }
    }
    fn take(&self) -> Vec<Socket> {
        let mut out = Vec::new();
        let mut buf = vec![0u8; 16384];
        // Some may be lost when very many close at once (ENOBUFS); reading simply goes on.
        for _ in 0..20_000 {
            let n = unsafe { libc::recv(self.0, buf.as_mut_ptr() as _, buf.len(), 0) };
            if n > 0 { parse(&buf[..n as usize], &mut out); continue }
            if n == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOBUFS) { break }
        }
        out
    }
}
impl Drop for Closing { fn drop(&mut self) { if self.0 >= 0 { unsafe { libc::close(self.0); } } } }

/// Which program holds each of these connections. Only this person's own programs can be seen.
fn owners(wanted: &HashSet<u32>) -> HashMap<u32, String> {
    let mut r = HashMap::new();
    let me = unsafe { libc::getuid() };
    for p in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        if !p.file_name().as_encoded_bytes().iter().all(u8::is_ascii_digit) || p.metadata().map_or(true, |m| m.uid() != me) { continue }
        for f in std::fs::read_dir(p.path().join("fd")).into_iter().flatten().flatten() {
            let Ok(l) = std::fs::read_link(f.path()) else { continue };
            let Some(i) = l.to_str().and_then(|l| l.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()) else { continue };
            if !wanted.contains(&i) || r.contains_key(&i) { continue }
            if let Ok(e) = std::fs::read_link(p.path().join("exe")) { r.insert(i, e.to_string_lossy().trim_end_matches(" (deleted)").to_string()); }
        }
        if r.len() == wanted.len() { break }
    }
    r
}

struct Meter {
    closing: Closing,
    /// The adapter in use, its network, and its counters at the last look.
    on: Option<(String, String, Bytes)>,
    named: Option<Instant>,
    seen: HashMap<u64, Bytes>,
    apps: HashMap<u64, String>,
    started: bool,
}

impl Meter {
    fn new() -> Self { Self { closing: Closing::new(), on: None, named: None, seen: HashMap::new(), apps: HashMap::new(), started: false } }

    /// Adds what was used since the last look.
    fn look(&mut self, h: &mut History, away: bool) {
        let now = os::adapter().and_then(|a| Some((os::counters(&a)?, a)));
        // The open ones first: one that closes in between is then in both lists, and its final count is used.
        let mut list = sockets();
        let closed = self.closing.take();
        let gone: HashSet<u64> = closed.iter().map(|s| s.cookie).collect();
        list.retain(|s| !gone.contains(&s.cookie));
        // Owners are looked up as soon as a connection appears, as it may be gone at the next look.
        let unknown: HashSet<u32> = list.iter().filter(|s| s.inode != 0 && !self.apps.contains_key(&s.cookie)).map(|s| s.inode).collect();
        if !unknown.is_empty() {
            let found = owners(&unknown);
            for s in &list { if unknown.contains(&s.inode) { self.apps.insert(s.cookie, found.get(&s.inode).cloned().unwrap_or_default()); } }
        }
        // New bytes for each connection. At the start they may be old, so they only set the mark.
        let new: Vec<(String, Bytes)> = list.iter().chain(&closed).filter_map(|s| {
            let old = self.seen.get(&s.cookie).copied().unwrap_or(if self.started { (0, 0) } else { s.bytes });
            let b = (s.bytes.0.saturating_sub(old.0), s.bytes.1.saturating_sub(old.1));
            let app = self.apps.get(&s.cookie).filter(|a| !a.is_empty() && b != (0, 0))?;
            Some((app.clone(), b))
        }).collect();
        self.started = true;
        self.seen = list.iter().map(|s| (s.cookie, s.bytes)).collect();
        let open = &self.seen;
        self.apps.retain(|k, _| open.contains_key(k));

        let Some((bytes, adapter)) = now else { self.on = None; return };
        let same = self.on.as_ref().is_some_and(|o| o.0 == adapter);
        // A Wi-Fi adapter can change networks without a word, so its name is asked for again now and then.
        let fresh = !same || self.named.is_none_or(|t| t.elapsed() > Duration::from_secs(10));
        if let Some((_, net, old)) = self.on.as_ref().filter(|_| same) {
            // Lower than before: the adapter was restarted and counts from zero again.
            let part = |n: u64, o: u64| if n >= o { n - o } else { n };
            let used = (part(bytes.0, old.0), part(bytes.1, old.1));
            if used != (0, 0) {
                h.count(net, date::now(), used, new, away);
            }
        }
        let name = if fresh { self.named = Some(Instant::now()); os::describe(&adapter).0 } else { self.on.take().unwrap().1 };
        h.nets.entry(name.clone()).or_default();
        self.on = Some((adapter, name, bytes));
    }
}

/// Asks the screen how long nobody has touched the PC. Wayland doesn't tell, so there it stays 0.
struct Idle(Option<(x11rb::rust_connection::RustConnection, u32)>);
impl Idle {
    fn new() -> Self {
        use x11rb::connection::Connection;
        if std::env::var_os("WAYLAND_DISPLAY").is_some() { return Self(None) }
        Self(x11rb::connect(None).ok().map(|(c, s)| { let r = c.setup().roots[s].root; (c, r) }))
    }
    fn away(&self) -> bool {
        use x11rb::protocol::screensaver::ConnectionExt;
        let Some((c, root)) = &self.0 else { return false };
        c.screensaver_query_info(*root).ok().and_then(|r| r.reply().ok()).is_some_and(|r| r.ms_since_user_input >= 300_000)
    }
}

/// Limits and the weekly summary while no window is open.
fn alerts(h: &History) {
    if os::tell("window", b'?').is_ok() { return } // the window says it itself
    let s = Settings::load(Some(os::folder().join("settings.txt")));
    let mut u = Ui::new(s, true, std::sync::mpsc::channel().0, Default::default());
    u.snap = Snapshot { nets: h.nets.iter().map(|(n, x)| (n.clone(), x.days.clone(), x.hours.clone())).collect(), ..Default::default() };
    let list = u.alerts();
    if !list.is_empty() { os::notify("Data limit", &list.join("\n")) }
    if let Some(n) = u.weekly_note() { os::notify("Weekly summary", &n) }
}

pub fn run() {
    let Ok(door) = os::listen("recorder") else { return }; // already running
    let _ = door.set_nonblocking(true);
    let dir = os::folder();
    let _ = std::fs::create_dir_all(&dir);
    unsafe { for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] { libc::signal(s, stop as *const () as libc::sighandler_t); } }
    let mut h = History::load(Some(dir.join("history.txt")));
    let (mut m, idle) = (Meter::new(), Idle::new());
    let (mut saved, mut round) = (Instant::now(), 0u32);
    while !STOP.load(Relaxed) {
        m.look(&mut h, idle.away());
        round += 1;
        if saved.elapsed() > Duration::from_secs(60) { let _ = h.save(); saved = Instant::now() }
        if round % 150 == 0 { alerts(&h) }
        let next = Instant::now() + Duration::from_secs(2);
        while !STOP.load(Relaxed) {
            let left = next.saturating_duration_since(Instant::now());
            if left.is_zero() { break }
            let mut p = libc::pollfd { fd: door.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            unsafe { libc::poll(&mut p, 1, left.as_millis() as i32 + 1); }
            let Ok((mut s, _)) = door.accept() else { continue };
            let mut b = [0u8];
            let _ = s.set_nonblocking(false);
            let _ = s.set_read_timeout(Some(Duration::from_millis(300)));
            if !os::trusted(&s) || s.read_exact(&mut b).is_err() { continue }
            match b[0] { b'f' => { m.look(&mut h, false); let _ = h.save(); saved = Instant::now() } b'q' => STOP.store(true, Relaxed), _ => {} }
            let _ = s.write_all(&b);
        }
    }
    let _ = h.save();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_kernels_answer() {
        let mut m = vec![0u8; 16 + 72 + 4 + 136];
        let n = m.len() as u32;
        m[..4].copy_from_slice(&n.to_ne_bytes());
        m[4..6].copy_from_slice(&20u16.to_ne_bytes());
        m[16] = 2;
        m[16 + 24] = 9; // 9.0.0.0
        m[16 + 44..16 + 52].copy_from_slice(&77u64.to_ne_bytes());
        m[16 + 68..16 + 72].copy_from_slice(&5u32.to_ne_bytes());
        m[88..90].copy_from_slice(&140u16.to_ne_bytes());
        m[90..92].copy_from_slice(&2u16.to_ne_bytes());
        m[92 + 120..92 + 128].copy_from_slice(&11u64.to_ne_bytes());
        m[92 + 128..92 + 136].copy_from_slice(&22u64.to_ne_bytes());
        let mut v = Vec::new();
        assert!(parse(&m, &mut v));
        assert_eq!(v, [Socket { cookie: 77, inode: 5, bytes: (22, 11) }]);
        m[16 + 24] = 127;
        assert!(parse(&m, &mut v) && v.len() == 1);
        for cut in 0..m.len() { parse(&m[..cut], &mut v); } // damaged answers never crash it
    }

    /// A real download from this PC to itself over a real address, with the kernel's own counters.
    #[test]
    fn sees_a_real_connection() {
        let Ok(u) = std::net::UdpSocket::bind("0.0.0.0:0") else { return };
        if u.connect("192.0.2.1:9").is_err() { return } // no network at all
        let ip = u.local_addr().unwrap().ip();
        let l = std::net::TcpListener::bind((ip, 0)).unwrap();
        let mut a = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (mut b, _) = l.accept().unwrap();
        a.write_all(&[1; 50_000]).unwrap();
        b.read_exact(&mut [0; 50_000]).unwrap();
        let inode = std::fs::metadata(format!("/proc/self/fd/{}", b.as_raw_fd())).unwrap().ino() as u32;
        let s = sockets().into_iter().find(|s| s.inode == inode).expect("the kernel lists it");
        assert_eq!(s.bytes.0, 50_000);
        assert_eq!(owners(&HashSet::from([inode]))[&inode], std::env::current_exe().unwrap().to_string_lossy());
        // More data and then goodbye: the announcement has the final count of the same connection.
        let closing = Closing::new();
        assert!(closing.0 >= 0);
        a.write_all(&[1; 7_000]).unwrap();
        b.read_exact(&mut [0; 7_000]).unwrap();
        drop((a, b));
        std::thread::sleep(Duration::from_millis(500));
        let told = closing.take();
        let last = told.iter().find(|c| c.cookie == s.cookie).unwrap_or_else(|| panic!("no goodbye from {s:?} in {told:?}"));
        assert!((57_000..=57_001).contains(&last.bytes.0), "{last:?}"); // the goodbye itself counts as one byte
    }
}
