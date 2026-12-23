//! Everything the shared code asks Windows for: networks, data use, app names and icons.
use crate::data::{capital, file_name, Bytes, Info, ICON};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
pub use windows::core::Result;
use windows::core::{Interface, GUID, HSTRING, PCWSTR};
use windows::Foundation::DateTime;
use windows::Management::Deployment::PackageManager;
use windows::Networking::Connectivity::*;
use windows::Win32::Foundation::{GENERIC_READ, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::*;

pub type Profile = ConnectionProfile;
pub type Adapter = GUID;
pub const NAME: &str = "Windows";
pub const SLASH: char = '\\';
/// Windows keeps its own record, so this app doesn't have to.
pub const RECORDER: bool = false;
pub const WM_DATA: u32 = WM_APP + 1;

fn time(t: i64) -> DateTime { DateTime { universal_time: t } }

pub fn start_thread() { unsafe { let _ = RoInitialize(RO_INIT_MULTITHREADED); } }
/// Tells the window that a message is waiting.
pub fn wake(window: usize) { unsafe { let _ = PostMessageW(Some(HWND(window as *mut _)), WM_DATA, WPARAM(0), LPARAM(0)); } }
pub fn flush() -> Result<()> { Ok(()) }

/// Every network Windows remembers. Some have more than one profile.
pub fn profiles() -> Result<HashMap<String, Vec<Profile>>> {
    let mut map: HashMap<String, Vec<Profile>> = HashMap::new();
    for p in NetworkInformation::GetConnectionProfiles()? {
        let Ok(n) = p.ProfileName() else { continue };
        let n = n.to_string_lossy();
        if !n.is_empty() { map.entry(n).or_default().push(p) }
    }
    Ok(map)
}
/// Bytes for each hour or day between two times.
pub fn usage(p: &Profile, from: i64, to: i64, hourly: bool) -> Result<Vec<Bytes>> {
    let by = if hourly { DataUsageGranularity::PerHour } else { DataUsageGranularity::PerDay };
    p.GetNetworkUsageAsync(time(from), time(to), by, NetworkUsageStates::default())?.join()?.into_iter().map(|u| Ok((u.BytesReceived()?, u.BytesSent()?))).collect()
}
pub fn apps(p: &Profile, from: i64, to: i64) -> Result<Vec<(String, Bytes)>> {
    p.GetAttributedNetworkUsageAsync(time(from), time(to), NetworkUsageStates::default())?.join()?.into_iter().map(|a| Ok((a.AttributionId()?.to_string_lossy(), (a.BytesReceived()?, a.BytesSent()?)))).collect()
}

/// The connected network, its adapter, and whether Windows treats it as limited.
pub fn current() -> (Option<String>, Option<GUID>, bool) {
    let Ok(p) = NetworkInformation::GetInternetConnectionProfile() else { return (None, None, false) };
    let limited = p.GetConnectionCost().and_then(|c| c.NetworkCostType()).is_ok_and(|t| t == NetworkCostType::Fixed || t == NetworkCostType::Variable);
    (p.ProfileName().ok().map(|n| n.to_string_lossy()), p.NetworkAdapter().and_then(|a| a.NetworkAdapterId()).ok(), limited)
}

// ---- names and icons ----

pub fn resolve(id: &str) -> Info {
    let plain = |name: &str| Info { name: name.into(), path: None, icon: None };
    if id.is_empty() { return plain("Not named by Windows") }
    if let Some(n) = id.strip_prefix("demo:") { return plain(n) }
    let low = id.to_lowercase();
    if low.starts_with("\\device\\") {
        let path = drive_path(&low);
        let file = file_name(&path);
        let stem = file.strip_suffix(".exe").unwrap_or(&file).to_string();
        if stem == "svchost" { return Info { name: "Windows services".into(), path: Some(path), icon: None } }
        let there = Path::new(&path).exists();
        let name = if there { description(&path) } else { None }.unwrap_or_else(|| capital(&stem.replace('_', " ")));
        return Info { name, icon: if there { exe_icon(&path) } else { None }, path: Some(path) };
    }
    if let Some((full, publisher)) = id.rsplit_once('_') {
        if publisher.len() == 13 && publisher.chars().all(|c| c.is_ascii_alphanumeric()) {
            return store_app(id).unwrap_or_else(|| plain(&capital(&spaced(full.rsplit('.').next().unwrap_or(full)))));
        }
    }
    plain(&id.replace("System\\", "System: "))
}

/// GamingServices -> Gaming Services
fn spaced(s: &str) -> String {
    let mut out = String::new();
    let mut lower = false;
    for c in s.chars() {
        if lower && c.is_ascii_uppercase() { out.push(' ') }
        lower = c.is_ascii_lowercase();
        out.push(c);
    }
    out
}


/// \device\harddiskvolume3\x.exe -> C:\x.exe
fn drive_path(id: &str) -> String {
    for d in b'A'..=b'Z' {
        let mut buf = [0u16; 512];
        let n = unsafe { QueryDosDeviceW(&HSTRING::from(format!("{}:", d as char)), Some(&mut buf)) };
        if n == 0 { continue }
        let end = buf.iter().position(|c| *c == 0).unwrap_or(0);
        let root = String::from_utf16_lossy(&buf[..end]).to_lowercase() + "\\";
        if let Some(rest) = id.strip_prefix(&root) { return format!("{}:\\{rest}", d as char) }
    }
    id.into()
}

fn description(path: &str) -> Option<String> {
    unsafe {
        let p = HSTRING::from(path);
        let size = GetFileVersionInfoSizeW(&p, None);
        if size == 0 { return None }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&p, None, size, data.as_mut_ptr() as _).ok()?;
        let (mut ptr, mut len) = (std::ptr::null_mut(), 0u32);
        if !VerQueryValueW(data.as_ptr() as _, &HSTRING::from("\\VarFileInfo\\Translation"), &mut ptr, &mut len).as_bool() || len < 4 { return None }
        let t = std::slice::from_raw_parts(ptr as *const u16, 2);
        let q = HSTRING::from(format!("\\StringFileInfo\\{:04x}{:04x}\\FileDescription", t[0], t[1]));
        if !VerQueryValueW(data.as_ptr() as _, &q, &mut ptr, &mut len).as_bool() || len == 0 { return None }
        let s = PCWSTR(ptr as *const u16).to_string().ok()?.trim().to_string();
        (!s.is_empty()).then_some(s)
    }
}

fn wic() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

fn pixels(f: &IWICImagingFactory, src: &IWICBitmapSource) -> Result<Arc<Vec<u8>>> {
    unsafe {
        let scale = f.CreateBitmapScaler()?;
        scale.Initialize(src, ICON, ICON, WICBitmapInterpolationModeFant)?;
        let conv = f.CreateFormatConverter()?;
        conv.Initialize(&scale, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut px = vec![0u8; (ICON * ICON * 4) as usize];
        conv.CopyPixels(std::ptr::null(), ICON * 4, &mut px)?;
        Ok(Arc::new(px))
    }
}

fn exe_icon(path: &str) -> Option<Arc<Vec<u8>>> {
    let mut name = [0u16; 260];
    for (i, c) in path.encode_utf16().enumerate() { if i >= 259 { return None } name[i] = c }
    let mut icons = [HICON::default()];
    unsafe {
        let n = PrivateExtractIconsW(&name, 0, ICON as i32, ICON as i32, Some(&mut icons), None, 0);
        if n == 0 || n == u32::MAX || icons[0].is_invalid() { return None }
        icon_pixels(icons[0])
    }
}

/// Copies an icon's pixels and frees the icon.
pub fn icon_pixels(i: HICON) -> Option<Arc<Vec<u8>>> {
    unsafe {
        let r = wic().and_then(|f| pixels(&f, &f.CreateBitmapFromHICON(i)?.cast()?));
        let _ = DestroyIcon(i);
        r.ok()
    }
}

fn image_icon(path: &str) -> Option<Arc<Vec<u8>>> {
    unsafe {
        let f = wic().ok()?;
        let d = f.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        pixels(&f, &d.GetFrame(0).ok()?.cast().ok()?).ok()
    }
}

fn store_app(family: &str) -> Option<Info> {
    let list = PackageManager::new().ok()?.FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::new(), &HSTRING::from(family)).ok()?;
    let p = list.into_iter().next()?;
    let name = p.DisplayName().ok()?.to_string_lossy();
    if name.trim().is_empty() || name.starts_with("ms-resource") { return None }
    let logo = p.Logo().and_then(|u| u.Path()).ok().map(|u| unescape(&u.to_string_lossy()).trim_start_matches('/').replace('/', "\\"));
    Some(Info { name, path: None, icon: logo.and_then(|l| image_icon(&l)) })
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex { Some(v) => { out.push(v); i += 3 } None => { out.push(b[i]); i += 1 } }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(resolve("").name, "Not named by Windows");
        assert_eq!(resolve("\\device\\nowhere\\language_server.exe").name, "Language server");
        assert_eq!(resolve("Fake.GamingServices_8wekyb3d8bbzz").name, "Gaming Services");
        assert_eq!(resolve("System\\IPv6 Control Message").name, "System: IPv6 Control Message");
        assert_eq!(unescape("/C:/Program%20Files/a%"), "/C:/Program Files/a%");
    }
}
