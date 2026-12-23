//! Asks GitHub for the newest version number. This is the only time the app uses the internet itself.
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

pub fn latest() -> Option<String> { tag(&get().ok()?) }

/// Linux has no built-in way to open a secure page, but nearly every system has curl.
#[cfg(target_os = "linux")]
fn get() -> std::io::Result<String> {
    let o = std::process::Command::new("curl").args(["-fsS", "--proto", "=https", "--max-time", "10", "--max-filesize", "262144", "-A", "DataUsage", "https://api.github.com/repos/sharvan-m/data_usage/releases/latest"]).stderr(std::process::Stdio::null()).output()?;
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

#[cfg(windows)]
use web::get;
#[cfg(windows)]
mod web {
    use windows::core::{w, Result, HSTRING, PCWSTR};
    use windows::Win32::Networking::WinHttp::*;

    struct Handle(*mut core::ffi::c_void);
    impl Handle { fn new(h: *mut core::ffi::c_void) -> Result<Self> { if h.is_null() { Err(windows::core::Error::from_thread()) } else { Ok(Self(h)) } } }
    impl Drop for Handle { fn drop(&mut self) { unsafe { let _ = WinHttpCloseHandle(self.0); } } }

    pub fn get() -> Result<String> {
        unsafe {
            let s = Handle::new(WinHttpOpen(&HSTRING::from("DataUsage"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
            WinHttpSetTimeouts(s.0, 10_000, 10_000, 10_000, 10_000)?;
            let c = Handle::new(WinHttpConnect(s.0, w!("api.github.com"), 443, 0))?;
            let r = Handle::new(WinHttpOpenRequest(c.0, w!("GET"), w!("/repos/sharvan-m/data_usage/releases/latest"), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE))?;
            WinHttpSendRequest(r.0, None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
            let mut all = Vec::new();
            let mut buf = [0u8; 8192];
            while all.len() < 1 << 18 {
                let mut n = 0;
                WinHttpReadData(r.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut n)?;
                if n == 0 { break }
                all.extend_from_slice(&buf[..n as usize]);
            }
            Ok(String::from_utf8_lossy(&all).into_owned())
        }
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
    #[ignore = "uses the internet"]
    fn github_answers() { assert!(numbers(&latest().unwrap()).unwrap() >= vec![2, 1, 0]) }
}
