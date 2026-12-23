//! Everything the shared code asks Linux for: the connected network, app names and icons, and the recorder.
use crate::data::{capital, file_name, Bytes, Info, ICON};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tiny_skia::Pixmap;

/// Linux has no list of remembered networks with their use, so there is nothing to put here.
#[derive(Clone)]
pub struct Profile;
pub type Adapter = String;
pub const NAME: &str = "Linux";
pub const SLASH: char = '/';
/// Our own recorder writes the history.
pub const RECORDER: bool = true;

#[derive(Debug)]
pub struct Error(String);
impl Error { pub fn message(&self) -> String { self.0.clone() } }
impl From<std::io::Error> for Error { fn from(e: std::io::Error) -> Self { Self(e.to_string()) } }
pub type Result<T> = std::result::Result<T, Error>;

pub fn start_thread() {}
/// Tells the window that a message is waiting. `window` is the number of an eventfd.
pub fn wake(window: usize) { let one = 1u64; unsafe { libc::write(window as i32, &one as *const u64 as _, 8); } }
pub fn profiles() -> Result<HashMap<String, Vec<Profile>>> { Ok(HashMap::new()) }
pub fn usage(_: &Profile, _: i64, _: i64, _: bool) -> Result<Vec<Bytes>> { Ok(vec![]) }
pub fn apps(_: &Profile, _: i64, _: i64) -> Result<Vec<(String, Bytes)>> { Ok(vec![]) }

// ---- folders and small helpers ----

fn home() -> PathBuf { std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into()) }
fn base(var: &str, other: &str) -> PathBuf { std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(other)) }
/// Where the history and the settings are kept.
pub fn folder() -> PathBuf { base("XDG_DATA_HOME", ".local/share").join("data-usage") }
pub fn config() -> PathBuf { base("XDG_CONFIG_HOME", ".config") }

/// What a command prints, or None if it isn't installed or failed.
pub fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(cmd).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}
/// Starts a program that lives on by itself.
pub fn launch(cmd: &mut Command) -> std::io::Result<()> {
    let mut c = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn()?;
    std::thread::spawn(move || c.wait());
    Ok(())
}
pub fn notify(title: &str, text: &str) { let _ = launch(Command::new("notify-send").args(["-a", "Data Usage", "-i", "data-usage", "--", title, text])); }

// ---- talking to the other copy of this app ----

fn address(what: &str) -> std::io::Result<SocketAddr> { SocketAddr::from_abstract_name(format!("data_usage_{what}_{}", unsafe { libc::getuid() })) }

/// Fails if this kind of copy is already running.
pub fn listen(what: &str) -> std::io::Result<UnixListener> { UnixListener::bind_addr(&address(what)?) }

/// Is the other end the same person? Anyone on this PC can knock on this kind of socket.
pub fn trusted(s: &UnixStream) -> bool {
    use std::os::fd::AsRawFd;
    let mut c = libc::ucred { pid: 0, uid: u32::MAX, gid: 0 };
    let mut n = size_of::<libc::ucred>() as libc::socklen_t;
    let r = unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, &mut c as *mut _ as _, &mut n) };
    r == 0 && c.uid == unsafe { libc::getuid() }
}

/// Sends one letter and waits for the answer.
pub fn tell(what: &str, letter: u8) -> std::io::Result<()> {
    let mut s = UnixStream::connect_addr(&address(what)?)?;
    if !trusted(&s) { return Err(std::io::Error::other("someone else is using this name")) }
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.write_all(&[letter])?;
    s.read_exact(&mut [0])
}

/// Has the recorder save everything up to now, starting it first if needed.
pub fn flush() -> Result<()> {
    if tell("recorder", b'f').is_ok() { return Ok(()) }
    launch(Command::new(std::env::current_exe()?).arg("--record"))?;
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        if tell("recorder", b'f').is_ok() { return Ok(()) }
    }
    Err(Error("the recorder didn't start".into()))
}

// ---- the connected network ----

/// The adapter the internet is reached through: the default route with the lowest cost.
pub fn adapter() -> Option<String> {
    let v4 = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    let four = v4.lines().skip(1).filter_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.get(1) == Some(&"00000000") && f.get(7) == Some(&"00000000")).then(|| (f[6].parse::<u32>().unwrap_or(0), f[0].to_string()))
    }).min();
    four.or_else(|| {
        let v6 = std::fs::read_to_string("/proc/net/ipv6_route").unwrap_or_default();
        v6.lines().filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() == 10 && f[1] == "00" && f[0].bytes().all(|b| b == b'0') && f[9] != "lo").then(|| (u32::from_str_radix(f[5], 16).unwrap_or(0), f[9].to_string()))
        }).min()
    }).map(|r| r.1)
}

/// Bytes received and sent by an adapter since it was started.
pub fn counters(adapter: &str) -> Option<Bytes> {
    let read = |n: &str| std::fs::read_to_string(format!("/sys/class/net/{adapter}/statistics/{n}")).ok()?.trim().parse().ok();
    Some((read("rx_bytes")?, read("tx_bytes")?))
}

/// The Wi-Fi name, asked from the driver.
fn wifi(adapter: &str) -> Option<String> {
    #[repr(C)]
    struct Request { name: [u8; 16], buf: *mut u8, len: u16, flags: u16, rest: [u8; 4] }
    let mut text = [0u8; 33];
    let mut r = Request { name: [0; 16], buf: text.as_mut_ptr(), len: 32, flags: 0, rest: [0; 4] };
    if adapter.len() > 15 { return None }
    r.name[..adapter.len()].copy_from_slice(adapter.as_bytes());
    let ok = unsafe {
        let s = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        if s < 0 { return None }
        let k = libc::ioctl(s, 0x8B1B as _, &mut r); // SIOCGIWESSID
        libc::close(s);
        k == 0
    };
    let n = String::from_utf8_lossy(&text[..(r.len as usize).min(32)]).trim_end_matches('\0').to_string();
    (ok && !n.is_empty()).then_some(n)
}

/// A network's name, and whether it is marked as limited.
pub fn describe(adapter: &str) -> (String, bool) {
    // NetworkManager knows the names people see in their settings.
    let nm = output("nmcli", &["-g", "GENERAL.CONNECTION,GENERAL.METERED", "device", "show", adapter]).unwrap_or_default();
    let mut lines = nm.lines();
    let name = lines.next().map(|n| n.replace("\\:", ":").replace("\\\\", "\\")).filter(|n| !n.is_empty() && n != "--");
    let metered = lines.next().is_some_and(|m| m.starts_with("yes"));
    (wifi(adapter).or(name).unwrap_or_else(|| format!("Network {adapter}")), metered)
}

pub fn current() -> (Option<String>, Option<Adapter>, bool) {
    let Some(a) = adapter() else { return (None, None, false) };
    let (name, metered) = describe(&a);
    (Some(name), Some(a), metered)
}

// ---- app names and icons ----

struct Entry { name: String, icon: Option<String> }

fn data_dirs() -> Vec<PathBuf> {
    let all = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or("/usr/local/share:/usr/share".into());
    let mut v = vec![base("XDG_DATA_HOME", ".local/share")];
    v.extend(all.split(':').map(PathBuf::from));
    v.extend(["/var/lib/snapd/desktop", "/var/lib/flatpak/exports/share"].map(PathBuf::from));
    v.dedup();
    v
}

/// Reads one menu entry: the names it can be found by, and what it shows.
fn entry(id: &str, text: &str) -> Option<(Vec<String>, Entry)> {
    let main = text.split_once("[Desktop Entry]")?.1;
    let main = main.split("\n[").next()?;
    let get = |k: &str| main.lines().find_map(|l| l.strip_prefix(k)?.trim_start().strip_prefix('=')).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    if get("Type").is_some_and(|t| t != "Application") || get("NoDisplay").as_deref() == Some("true") { return None }
    let exec = get("Exec").unwrap_or_default();
    // The program is the first word that isn't a wrapper or a setting: "env A=1 /usr/bin/app --new %U".
    let word = exec.split_whitespace().map(|w| w.trim_matches('"')).find(|w| *w != "env" && !w.contains('=')).unwrap_or("").to_string();
    let mut keys = vec![file_name(&word), id.to_lowercase()];
    keys.extend(get("StartupWMClass").map(|k| k.to_lowercase()));
    keys.extend(id.rsplit('.').next().map(str::to_lowercase));
    if ["flatpak", "snap", "sh", "bash", "python3", ""].contains(&keys[0].as_str()) { keys.remove(0); }
    Some((keys, Entry { name: get("Name")?, icon: get("Icon") }))
}

fn menu() -> &'static HashMap<String, Arc<Entry>> {
    static MENU: OnceLock<HashMap<String, Arc<Entry>>> = OnceLock::new();
    MENU.get_or_init(|| {
        let mut m = HashMap::new();
        for d in data_dirs() {
            for f in std::fs::read_dir(d.join("applications")).into_iter().flatten().flatten() {
                let p = f.path();
                if p.extension().is_none_or(|e| e != "desktop") { continue }
                let id = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let Some((keys, e)) = std::fs::read(&p).ok().and_then(|t| entry(&id, &String::from_utf8_lossy(&t))) else { continue };
                let e = Arc::new(e);
                for k in keys { m.entry(k).or_insert(e.clone()); }
            }
        }
        m
    })
}

/// Makes a picture smaller by averaging, in the byte order the drawing code wants.
pub fn shrink(p: &Pixmap, n: u32) -> Arc<Vec<u8>> {
    let (w, h) = (p.width(), p.height());
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let (x0, y0) = (x * w / n, y * h / n);
            let (x1, y1) = (((x + 1) * w).div_ceil(n).clamp(x0 + 1, w), ((y + 1) * h).div_ceil(n).clamp(y0 + 1, h));
            let mut s = [0u32; 4];
            for v in y0..y1 { for u in x0..x1 { let at = ((v * w + u) * 4) as usize; for (a, b) in s.iter_mut().zip(&p.data()[at..at + 4]) { *a += *b as u32 } } }
            let k = (x1 - x0) * (y1 - y0);
            out.extend([s[2], s[1], s[0], s[3]].map(|v| (v / k) as u8));
        }
    }
    Arc::new(out)
}

fn icon(name: &str) -> Option<Arc<Vec<u8>>> {
    let load = |p: &Path| Pixmap::load_png(p).ok().filter(|p| p.width() <= 1024 && p.height() <= 1024).map(|p| shrink(&p, ICON));
    if name.starts_with('/') { return load(Path::new(name)) }
    if name.contains('/') { return None }
    for d in data_dirs() {
        for s in ["48x48", "64x64", "96x96", "128x128", "256x256", "512x512", "32x32"] {
            if let Some(i) = load(&d.join(format!("icons/hicolor/{s}/apps/{name}.png"))) { return Some(i) }
        }
        if let Some(i) = load(&d.join(format!("pixmaps/{name}.png"))) { return Some(i) }
    }
    None
}

/// Name and icon for the path of a program.
pub fn resolve(id: &str) -> Info {
    let plain = |name: &str| Info { name: name.into(), path: None, icon: None };
    if id.is_empty() { return plain("Not named by Linux") }
    if let Some(n) = id.strip_prefix("demo:") { return plain(n) }
    let file = file_name(id);
    let stem = file.strip_suffix(".bin").or(file.strip_suffix("-bin")).unwrap_or(&file).to_string();
    match menu().get(&file).or_else(|| menu().get(&stem)) {
        Some(e) => Info { name: e.name.clone(), path: Some(id.into()), icon: e.icon.as_deref().and_then(icon) },
        None => Info { name: capital(&stem.replace(['_', '-'], " ")), path: Some(id.into()), icon: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_entries() {
        let (k, e) = entry("org.mozilla.firefox", "[Desktop Entry]\nType=Application\nName=Firefox\nName[de]=Feuerfuchs\nExec=env A=1 /usr/lib/firefox/firefox %u\nIcon=firefox\n[Desktop Action x]\nName=New Window\n").unwrap();
        assert_eq!((k[0].as_str(), e.name.as_str(), e.icon.as_deref()), ("firefox", "Firefox", Some("firefox")));
        assert!(entry("x", "[Desktop Entry]\nType=Link\nName=X\n").is_none());
        assert!(!entry("a.B", "[Desktop Entry]\nName=B\nExec=flatpak run a.B\n").unwrap().0.contains(&"flatpak".to_string()));
    }

    #[test]
    fn names() {
        assert_eq!(resolve("").name, "Not named by Linux");
        assert_eq!(resolve("/nowhere/language_server").name, "Language server");
        assert!(icon("../../etc/passwd").is_none());
    }

    #[test]
    fn shrinking_averages_and_swaps_colours() {
        let mut p = Pixmap::new(4, 4).unwrap();
        p.fill(tiny_skia::Color::from_rgba8(200, 100, 0, 255));
        assert_eq!(&shrink(&p, 2)[..4], &[0, 100, 200, 255]);
        assert_eq!(shrink(&p, 9).len(), 9 * 9 * 4);
    }
}
