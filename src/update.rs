//! Finds, downloads and installs new versions from GitHub. This is the only time the app uses the internet itself.
//! A download is only used if its SHA-256 is the one GitHub lists for that file.
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const PAGE: &str = "https://github.com/sharvan-m/data_usage/releases/latest";
pub const MINE: &str = env!("CARGO_PKG_VERSION");

fn numbers(v: &str) -> Option<Vec<u32>> {
    let n: Option<Vec<u32>> = v.trim_start_matches('v').split('.').map(|p| p.parse().ok()).collect();
    n.filter(|n| n.len() == 3)
}
/// Is `v` a later version than this one?
pub fn newer(v: &str) -> bool { newer_than(v, MINE) }
fn newer_than(v: &str, mine: &str) -> bool { matches!((numbers(v), numbers(mine)), (Some(a), Some(b)) if a > b) }

/// Takes "2.3.0" out of `"tag_name": "v2.3.0"`. Anything that isn't a plain version is ignored.
fn tag(json: &str) -> Option<String> {
    let rest = json.split_once("\"tag_name\"")?.1.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let n = numbers(rest.split('"').next()?)?;
    Some(format!("{}.{}.{}", n[0], n[1], n[2]))
}

/// What became of looking for a new version, or of installing it.
#[derive(Clone, PartialEq, Debug)]
pub enum News {
    Unreachable,
    Latest,
    Loading(String),
    /// Downloaded and checked.
    Ready(String),
    /// There is one, but it can't be installed from here.
    ByHand(String),
    /// Installing didn't work, and why. The old version is still in place.
    Undone(String),
    /// In place; only a restart is missing.
    Installed,
}

const API: &str = "https://api.github.com/repos/sharvan-m/data_usage/releases/latest";
/// The checked download and its SHA-256. Held while looking or installing, so the two never mix.
static READY: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

/// This program's own file. Remembered, as Linux gives another answer once the file is replaced.
fn me() -> PathBuf { static ME: OnceLock<PathBuf> = OnceLock::new(); ME.get_or_init(|| std::env::current_exe().unwrap_or_default()).clone() }

/// The SHA-256 GitHub lists for a file. Quotes inside other texts are escaped, so they can't pass for a name.
fn listed(json: &str, name: &str) -> Option<String> {
    let value = |s: &str| -> Option<String> { Some(s.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?.split('"').next()?.to_string()) };
    let rest = json.split("\"name\"").skip(1).find(|r| value(r).as_deref() == Some(name))?;
    let sum = value(rest.split_once("\"digest\"")?.1)?.strip_prefix("sha256:")?.to_lowercase();
    (sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit())).then_some(sum)
}
fn sha256(b: &[u8]) -> String { Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect() }
fn matches(file: &Path, sum: &str) -> bool { std::fs::read(file).is_ok_and(|b| sha256(&b) == sum) }

/// Asks for the newest version and downloads it if it is newer than this one.
pub fn check(say: impl Fn(News)) {
    let mut ready = READY.lock().unwrap();
    let Some((json, v)) = get(API, 1 << 18).ok().and_then(|b| { let j = String::from_utf8_lossy(&b).into_owned(); let v = tag(&j)?; Some((j, v)) }) else { return say(News::Unreachable) };
    let place = place();
    if !newer(&v) {
        if let Some((file, _)) = &place { let _ = std::fs::remove_file(file); }
        *ready = None;
        return say(News::Latest);
    }
    let Some((file, name)) = place else { return say(News::ByHand(v)) };
    let Some(sum) = listed(&json, name) else { return say(News::ByHand(v)) };
    // It may still be there from last time.
    if !matches(&file, &sum) {
        say(News::Loading(v.clone()));
        *ready = None;
        let got = get(&format!("https://github.com/sharvan-m/data_usage/releases/download/v{v}/{name}"), 1 << 25);
        let kept = got.is_ok_and(|b| sha256(&b) == sum && std::fs::write(&file, b).is_ok());
        if !kept { return say(News::ByHand(v)) }
    }
    *ready = Some((file, sum));
    say(News::Ready(v))
}

/// Puts the downloaded version in the place of this one.
pub fn install() -> News {
    let mut ready = READY.lock().unwrap();
    let Some((file, sum)) = ready.clone() else { return News::Undone("There is no downloaded version. Choose \"Check now\" first.".into()) };
    if !matches(&file, &sum) { *ready = None; return News::Undone("The downloaded file has changed since. Choose \"Check now\" to get it again.".into()) }
    match replace(&file) { Ok(()) => { *ready = None; News::Installed } Err(e) => News::Undone(e) }
}

#[cfg(windows)]
use windows_part::*;
#[cfg(windows)]
pub use windows_part::{restart, tidy};
#[cfg(windows)]
mod windows_part {
    use super::me;
    use std::path::{Path, PathBuf};
    use windows::core::{w, Error, Result, HSTRING, PCWSTR};
    use windows::Win32::Networking::WinHttp::*;

    /// Where a download is kept, and which file this PC needs.
    pub fn place() -> Option<(PathBuf, &'static str)> { Some((me().with_extension("new"), if cfg!(target_arch = "aarch64") { "DataUsage-windows-arm64.exe" } else { "DataUsage-windows-x64.exe" })) }

    /// Windows doesn't let go of a running program's file, but it can be renamed.
    pub fn replace(new: &Path) -> std::result::Result<(), String> {
        let (exe, old) = (me(), me().with_extension("old"));
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&exe, &old).map_err(|e| format!("Couldn't update: {e}"))?;
        std::fs::rename(new, &exe).map_err(|e| { let _ = std::fs::rename(&old, &exe); format!("Couldn't update: {e}") })
    }
    /// Opens the new version. Called when this one's window is gone.
    pub fn restart() -> std::io::Result<()> { std::process::Command::new(me()).spawn().map(|_| ()) }
    /// Deletes the version before this one, which may need a moment to end.
    pub fn tidy() {
        let old = me().with_extension("old");
        for _ in 0..20 {
            if !old.exists() || std::fs::remove_file(&old).is_ok() { return }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }

    struct Handle(*mut core::ffi::c_void);
    impl Handle { fn new(h: *mut core::ffi::c_void) -> Result<Self> { if h.is_null() { Err(Error::from_thread()) } else { Ok(Self(h)) } } }
    impl Drop for Handle { fn drop(&mut self) { unsafe { let _ = WinHttpCloseHandle(self.0); } } }

    /// Reads a secure page. Windows follows redirects, but never to an insecure one.
    pub fn get(url: &str, most: usize) -> Result<Vec<u8>> {
        let (host, path) = url.trim_start_matches("https://").split_once('/').unwrap_or((url, ""));
        unsafe {
            let s = Handle::new(WinHttpOpen(&HSTRING::from("DataUsage"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
            WinHttpSetTimeouts(s.0, 10_000, 10_000, 10_000, 10_000)?;
            let c = Handle::new(WinHttpConnect(s.0, &HSTRING::from(host), 443, 0))?;
            let r = Handle::new(WinHttpOpenRequest(c.0, w!("GET"), &HSTRING::from(format!("/{path}")), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE))?;
            WinHttpSendRequest(r.0, None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
            let mut all = Vec::new();
            let mut buf = [0u8; 8192];
            while all.len() < most {
                let mut n = 0;
                WinHttpReadData(r.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut n)?;
                if n == 0 { break }
                all.extend_from_slice(&buf[..n as usize]);
            }
            Ok(all)
        }
    }
}

#[cfg(target_os = "linux")]
use linux_part::*;
#[cfg(target_os = "linux")]
pub use linux_part::restart;
#[cfg(target_os = "linux")]
mod linux_part {
    use super::me;
    use crate::os;
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    /// Where a download is kept, and which file this PC needs: the .deb if that's how the app was installed,
    /// the .tar.gz if the program's folder belongs to this person, and none otherwise.
    pub fn place() -> Option<(PathBuf, &'static str)> {
        let (exe, arm) = (me(), cfg!(target_arch = "aarch64"));
        let name = if exe.starts_with("/usr") {
            os::output("dpkg", &["-S", exe.to_str()?])?;
            os::output("pkexec", &["--version"])?;
            if arm { "DataUsage-linux-arm64.deb" } else { "DataUsage-linux-x64.deb" }
        } else {
            let dir = std::ffi::CString::new(exe.parent()?.as_os_str().as_bytes()).ok()?;
            if unsafe { libc::access(dir.as_ptr(), libc::W_OK) } != 0 { return None }
            if arm { "DataUsage-linux-arm64.tar.gz" } else { "DataUsage-linux-x64.tar.gz" }
        };
        let dir = os::folder().join("update");
        std::fs::create_dir_all(&dir).ok()?;
        Some((dir.join(name), name))
    }

    pub fn replace(new: &Path) -> Result<(), String> {
        let said = |e: std::io::Error| format!("Couldn't update: {e}");
        if new.extension().is_some_and(|e| e == "deb") {
            // The system asks for the password itself.
            let done = Command::new("pkexec").args(["dpkg", "-i"]).arg(new).stdin(Stdio::null()).status().map_err(said)?;
            if !done.success() { return Err(match done.code() { Some(126 | 127) => "Nothing was changed, because the system didn't get your permission.".into(), _ => "Couldn't update: the package wasn't installed.".to_string() }) }
        } else {
            let (exe, dir) = (me(), new.parent().unwrap_or(Path::new("/")));
            let done = Command::new("tar").arg("-xzf").arg(new).arg("-C").arg(dir).args(["--strip-components=1", "--no-same-owner"]).stdin(Stdio::null()).status().map_err(said)?;
            if !done.success() { return Err("Couldn't update: the download couldn't be unpacked.".into()) }
            // Copied next to the program first, so it is replaced in one step.
            let next = exe.with_file_name(".data-usage.new");
            std::fs::copy(dir.join("data-usage"), &next).map_err(said)?;
            std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755)).map_err(said)?;
            std::fs::rename(&next, &exe).map_err(said)?;
        }
        if let Some(d) = new.parent() { let _ = std::fs::remove_dir_all(d); }
        Ok(())
    }

    /// Opens the new version. The recorder ends first, so the new version starts its own.
    pub fn restart() -> std::io::Result<()> {
        let _ = os::tell("recorder", b'q');
        for _ in 0..30 {
            if os::tell("recorder", b'?').is_err() { break }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        os::launch(&mut Command::new(me()))
    }

    /// Linux has no built-in way to open a secure page, but nearly every system has curl.
    pub fn get(url: &str, most: usize) -> std::io::Result<Vec<u8>> {
        let o = Command::new("curl").args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "10", "--max-time", "180", "--max-filesize", &most.to_string(), "-A", "DataUsage", url]).stderr(Stdio::null()).output()?;
        if o.status.success() { Ok(o.stdout) } else { Err(std::io::Error::other("no answer")) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        for (v, mine, yes) in [("2.10.0", "2.9.9", true), ("v3.0.0", "2.9.9", true), ("2.2.0", "2.2.0", false), ("2.1.9", "2.2.0", false), ("latest", "2.2.0", false), ("9", "2.2.0", false)] { assert_eq!(newer_than(v, mine), yes, "{v}") }
        assert_eq!(tag("{\"a\":1,\"tag_name\": \"v2.3.0\",\"x\":2}").as_deref(), Some("2.3.0"));
        for bad in ["", "{\"message\":\"Not Found\"}", "{\"tag_name\":\"v2; rm\"}"] { assert_eq!(tag(bad), None) }
    }

    #[test]
    fn only_the_listed_file_is_used() {
        let sum = "ab".repeat(32);
        let json = format!(r#"{{"tag_name":"v9.0.0","assets":[{{"name":"A.exe","digest":"sha256:{}"}},{{"name": "B.exe","digest": "sha256:{sum}"}},{{"name":"C.exe","digest":null}}],"body":"\"name\":\"D.exe\",\"digest\":\"sha256:{sum}\""}}"#, "cd".repeat(32));
        assert_eq!(listed(&json, "B.exe"), Some(sum));
        for bad in ["C.exe", "D.exe", "E.exe"] { assert_eq!(listed(&json, bad), None, "{bad}") }
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    #[ignore = "uses the internet"]
    fn github_answers() {
        let json = String::from_utf8(get(API, 1 << 18).unwrap()).unwrap();
        assert!(numbers(&tag(&json).unwrap()).unwrap() >= vec![2, 4, 0]);
        assert!(listed(&json, "DataUsage-windows-x64.exe").is_some() && listed(&json, "DataUsage-linux-x64.deb").is_some());
    }
}
