//! Reads the data-use history that Windows already keeps, on its own thread. Nothing leaves the PC.
use crate::date;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::Arc;
use windows::core::{Interface, Result, GUID, HSTRING, PCWSTR};
use windows::Foundation::DateTime;
use windows::Management::Deployment::PackageManager;
use windows::Networking::Connectivity::*;
use windows::Win32::Foundation::{GENERIC_READ, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::*;

pub type Bytes = (u64, u64); // downloaded, uploaded
pub type Days = BTreeMap<i64, Bytes>;
pub const KEEP_DAYS: i64 = 60; // Windows keeps about 60 days
pub const ICON: u32 = 48;
pub const WM_DATA: u32 = WM_APP + 1;

pub enum Cmd {
    Load { id: u32, from: i64, net: String, refresh: bool },
    Detail { app: String, ids: HashSet<String>, net: String },
}

pub enum Msg {
    Status(String),
    Snapshot(Snapshot),
    Hours(HashMap<String, Vec<Bytes>>),
    Apps(u32, Vec<App>),
    Detail(String, Vec<(i64, u64)>),
    Known(Vec<String>),
}

#[derive(Default, Clone)]
pub struct Snapshot {
    pub nets: Vec<(String, Days)>,
    pub current: Option<String>,
    pub adapter: Option<GUID>,
}

pub struct App {
    pub name: String,
    pub path: Option<String>,
    pub icon: Option<Arc<Vec<u8>>>,
    pub ids: HashSet<String>,
    pub use_: Bytes,
    pub by_net: Vec<(String, u64)>,
}

#[derive(Clone)]
pub struct Info { name: String, path: Option<String>, icon: Option<Arc<Vec<u8>>> }

pub fn total(b: Bytes) -> u64 { b.0 + b.1 }
fn add(a: &mut Bytes, b: Bytes) { a.0 += b.0; a.1 += b.1; }

pub struct Worker {
    pub out: Sender<Msg>,
    pub window: usize,
    pub latest: Arc<AtomicU32>,
    pub known: Vec<String>,
    pub demo: bool,
    pub profiles: HashMap<String, Vec<ConnectionProfile>>,
    pub active: Vec<String>,
    pub days: HashMap<String, Days>,
    pub apps: HashMap<(String, i64, i64), HashMap<String, Bytes>>,
    pub infos: HashMap<String, Info>,
}

impl Worker {
    fn send(&self, m: Msg) {
        let _ = self.out.send(m);
        unsafe { let _ = PostMessageW(Some(HWND(self.window as *mut _)), WM_DATA, WPARAM(0), LPARAM(0)); }
    }

    pub fn run(mut self, cmds: Receiver<Cmd>) {
        unsafe { let _ = RoInitialize(RO_INIT_MULTITHREADED); }
        // Networks used long ago are checked one at a time, only while nothing else is waiting.
        let mut old: Option<Vec<String>> = None;
        let mut found = Vec::new();
        loop {
            let scanning = old.as_ref().is_some_and(|o| !o.is_empty());
            let cmd = if scanning {
                match cmds.try_recv() { Ok(c) => Some(c), Err(TryRecvError::Empty) => None, Err(_) => return }
            } else {
                match cmds.recv() { Ok(c) => Some(c), Err(_) => return }
            };
            match cmd {
                Some(Cmd::Load { id, from, net, refresh }) => {
                    if id != self.latest.load(Ordering::Relaxed) { continue }
                    self.send(Msg::Status("Reading from Windows...".into()));
                    if let Err(e) = self.load(id, from, &net, refresh) {
                        self.send(Msg::Status(format!("Couldn't read from Windows: {}", e.message())));
                        continue;
                    }
                    if old.is_none() { old = Some(self.profiles.keys().cloned().collect()) }
                    let busy = old.as_ref().is_some_and(|o| !o.is_empty());
                    self.send(Msg::Status(if busy { "Checking your older networks in the background...".into() } else { updated() }));
                }
                Some(Cmd::Detail { app, ids, net }) => {
                    let days = self.detail(&ids, &net).unwrap_or_default();
                    self.send(Msg::Detail(app, days));
                }
                None => {
                    let Some(list) = old.as_mut() else { continue };
                    let Some(name) = list.pop() else { continue };
                    let last = list.is_empty();
                    if self.net_days(&name, false).is_ok_and(|d| d.values().any(|b| total(*b) > 0)) { found.push(name) }
                    if last {
                        for n in &found { if !self.active.contains(n) { self.active.push(n.clone()) } }
                        self.send(Msg::Known(found.clone()));
                        self.snapshot();
                        self.send(Msg::Status(updated()));
                    }
                }
            }
        }
    }

    fn snapshot(&self) {
        let (current, adapter) = if self.demo { (Some("Home Wi-Fi".into()), None) } else { current() };
        let nets = self.active.iter().map(|n| (n.clone(), self.days.get(n).cloned().unwrap_or_default())).collect();
        self.send(Msg::Snapshot(Snapshot { nets, current, adapter }));
    }

    fn load(&mut self, id: u32, from: i64, net: &str, refresh: bool) -> Result<()> {
        let now_on = if self.demo {
            self.profiles = DEMO_NETS.iter().map(|n| (n.0.to_string(), Vec::new())).collect();
            Some("Home Wi-Fi".to_string())
        } else {
            let mut map: HashMap<String, Vec<ConnectionProfile>> = HashMap::new();
            for p in NetworkInformation::GetConnectionProfiles()? {
                let n = p.ProfileName()?.to_string_lossy();
                if !n.is_empty() { map.entry(n).or_default().push(p) }
            }
            self.profiles = map;
            current().0
        };
        for n in self.known.iter().chain(now_on.iter()) {
            if self.profiles.contains_key(n) && !self.active.contains(n) { self.active.push(n.clone()) }
        }
        self.active.retain(|n| self.profiles.contains_key(n));
        // Only the connected network can have changed, so only it is read again.
        for n in self.active.clone() { self.net_days(&n, refresh && Some(&n) == now_on.as_ref())?; }
        self.snapshot();

        let targets: Vec<String> = self.active.iter().filter(|n| net.is_empty() || *n == net).cloned().collect();
        let used = |s: &Self, n: &str, from: i64| s.days.get(n).is_some_and(|d| d.range(from..).any(|(_, b)| total(*b) > 0));
        if from == date::today() {
            let mut h = HashMap::new();
            for n in &targets { if used(self, n, from) { h.insert(n.clone(), self.hours(n)?); } }
            self.send(Msg::Hours(h));
        }
        self.send(Msg::Status("Reading apps...".into()));
        let mut per = Vec::new();
        for n in &targets {
            if id != self.latest.load(Ordering::Relaxed) { return Ok(()) }
            if used(self, n, from) { per.push((n.clone(), self.raw_apps(n, from, date::today(), refresh && Some(n) == now_on.as_ref())?)) }
        }
        let rows = self.merge(per);
        self.send(Msg::Apps(id, rows));
        Ok(())
    }

    fn query(&self, net: &str, from: i64, by: DataUsageGranularity) -> Result<Vec<Bytes>> {
        let mut sum: Vec<Bytes> = Vec::new();
        for p in self.profiles.get(net).into_iter().flatten() {
            let list = p.GetNetworkUsageAsync(time(date::start_of(from)), time(date::now()), by, NetworkUsageStates::default())?.join()?;
            for (i, u) in list.into_iter().enumerate() {
                if sum.len() <= i { sum.push((0, 0)) }
                add(&mut sum[i], (u.BytesReceived()?, u.BytesSent()?));
            }
        }
        Ok(sum)
    }

    fn net_days(&mut self, net: &str, refresh: bool) -> Result<&Days> {
        if refresh || !self.days.contains_key(net) {
            let from = date::today() + 1 - KEEP_DAYS;
            let list = if self.demo { demo_days(net) } else { self.query(net, from, DataUsageGranularity::PerDay)? };
            self.days.insert(net.into(), list.into_iter().enumerate().map(|(i, b)| (from + i as i64, b)).collect());
        }
        Ok(&self.days[net])
    }

    fn hours(&self, net: &str) -> Result<Vec<Bytes>> {
        if self.demo {
            let t = self.days[net][&date::today()];
            let n = date::hour() + 1;
            let w: Vec<u64> = (0..n).map(|h| (h as u64 * 37 + 11) % 23 + 1).collect();
            let s: u64 = w.iter().sum();
            return Ok(w.iter().map(|x| (t.0 * x / s, t.1 * x / s)).collect());
        }
        self.query(net, date::today(), DataUsageGranularity::PerHour)
    }

    /// Bytes for each raw app id on one network, from the start of `from` to the end of `to`.
    fn raw_apps(&mut self, net: &str, from: i64, to: i64, refresh: bool) -> Result<HashMap<String, Bytes>> {
        let key = (net.to_string(), from, to);
        if !refresh { if let Some(r) = self.apps.get(&key) { return Ok(r.clone()) } }
        let mut r: HashMap<String, Bytes> = HashMap::new();
        if self.demo {
            let mut t = (0, 0);
            for (_, b) in self.days[net].range(from..=to) { add(&mut t, *b) }
            for (name, share) in DEMO_APPS { r.insert(format!("demo:{name}"), (t.0 * share / 100, t.1 * share / 100)); }
        }
        let end = if to >= date::today() { date::now() } else { date::start_of(to + 1) - 10_000_000 };
        for p in self.profiles.get(net).into_iter().flatten() {
            for a in p.GetAttributedNetworkUsageAsync(time(date::start_of(from)), time(end), NetworkUsageStates::default())?.join()? {
                add(r.entry(a.AttributionId()?.to_string_lossy()).or_default(), (a.BytesReceived()?, a.BytesSent()?));
            }
        }
        self.apps.insert(key, r.clone());
        Ok(r)
    }

    fn detail(&mut self, ids: &HashSet<String>, net: &str) -> Result<Vec<(i64, u64)>> {
        let today = date::today();
        let mut out = Vec::new();
        for day in (today - 6..=today).rev() {
            let mut sum = 0;
            for n in self.active.clone() {
                if (!net.is_empty() && n != net) || self.days[&n].get(&day).is_none_or(|b| total(*b) == 0) { continue }
                let r = self.raw_apps(&n, day, day, day == today)?;
                sum += r.iter().filter(|(k, _)| ids.contains(*k)).map(|(_, b)| total(*b)).sum::<u64>();
            }
            out.push((day, sum));
        }
        Ok(out)
    }

    fn info(&mut self, id: &str) -> Info {
        self.infos.entry(id.into()).or_insert_with(|| resolve(id)).clone()
    }

    /// Joins networks and app versions into one row per app, biggest first.
    fn merge(&mut self, per: Vec<(String, HashMap<String, Bytes>)>) -> Vec<App> {
        let ids: HashSet<String> = per.iter().flat_map(|p| p.1.keys().cloned()).collect();
        // An updated app's old .exe is often deleted, so borrow the name from a version that still exists.
        let mut alive: HashMap<String, Info> = HashMap::new();
        for id in &ids {
            let i = self.info(id);
            if let Some(p) = i.path.as_deref().filter(|p| Path::new(p).exists()) { alive.insert(file_name(p), i.clone()); }
        }
        let mut rows: HashMap<String, App> = HashMap::new();
        for (net, list) in per {
            for (id, b) in list {
                let mut i = self.info(&id);
                if let Some(p) = i.path.clone().filter(|p| !Path::new(p).exists()) {
                    if let Some(x) = alive.get(&file_name(&p)) { i = x.clone() }
                }
                let row = rows.entry(i.name.to_lowercase()).or_insert_with(|| App { name: i.name, path: i.path, icon: None, ids: HashSet::new(), use_: (0, 0), by_net: Vec::new() });
                if row.icon.is_none() { row.icon = i.icon }
                add(&mut row.use_, b);
                row.ids.insert(id);
                match row.by_net.iter_mut().find(|x| x.0 == net) { Some(x) => x.1 += total(b), None => row.by_net.push((net.clone(), total(b))) }
            }
        }
        let mut v: Vec<App> = rows.into_values().collect();
        for a in &mut v { a.by_net.sort_by_key(|x| std::cmp::Reverse(x.1)) }
        v.sort_by(|a, b| total(b.use_).cmp(&total(a.use_)).then(a.name.cmp(&b.name)));
        v
    }
}

fn updated() -> String { format!("Updated {}", date::clock()) }
fn time(t: i64) -> DateTime { DateTime { universal_time: t } }
fn file_name(p: &str) -> String { p.rsplit('\\').next().unwrap_or(p).to_lowercase() }

fn current() -> (Option<String>, Option<GUID>) {
    let Ok(p) = NetworkInformation::GetInternetConnectionProfile() else { return (None, None) };
    (p.ProfileName().ok().map(|n| n.to_string_lossy()), p.NetworkAdapter().and_then(|a| a.NetworkAdapterId()).ok())
}

// ---- names and icons ----

fn resolve(id: &str) -> Info {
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

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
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

// ---- made-up data for --demo and the README pictures ----

const DEMO_NETS: [(&str, u64); 4] = [("Home Wi-Fi", 1900), ("Office", 700), ("Phone Hotspot", 160), ("Library", 60)];
const DEMO_APPS: [(&str, u64); 9] = [("Web browser", 34), ("Video player", 21), ("Cloud drive", 14), ("Game launcher", 11), ("Windows services", 8), ("Music", 5), ("Code editor", 4), ("Mail", 2), ("Weather", 1)];

fn demo_days(net: &str) -> Vec<Bytes> {
    let base = DEMO_NETS.iter().find(|n| n.0 == net).map_or(0, |n| n.1) << 20;
    let mut seed = net.len() as u64 * 7919 + 17;
    (0..KEEP_DAYS).map(|_| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let k = seed >> 33;
        (base * (20 + k % 160) / 100, base * (4 + (k >> 9) % 38) / 100)
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker() -> Worker {
        Worker { out: std::sync::mpsc::channel().0, window: 0, latest: Default::default(), known: vec![], demo: true, profiles: Default::default(), active: vec![], days: Default::default(), apps: Default::default(), infos: Default::default() }
    }

    #[test]
    fn merge_adds_networks_and_sorts() {
        let per = |a, b| HashMap::from([("demo:A".to_string(), (a, 1)), ("demo:B".to_string(), (b, 0))]);
        let r = worker().merge(vec![("x".into(), per(5, 1)), ("y".into(), per(10, 2))]);
        assert_eq!((r[0].name.as_str(), r[0].use_, r[1].use_), ("A", (15, 2), (3, 0)));
        assert_eq!(r[0].by_net, vec![("y".to_string(), 11), ("x".to_string(), 6)]);
    }

    #[test]
    fn names() {
        assert_eq!(resolve("").name, "Not named by Windows");
        assert_eq!(resolve("\\device\\nowhere\\language_server.exe").name, "Language server");
        assert_eq!(resolve("Fake.GamingServices_8wekyb3d8bbzz").name, "Gaming Services");
        assert_eq!(resolve("System\\IPv6 Control Message").name, "System: IPv6 Control Message");
        assert_eq!(unescape("/C:/Program%20Files/a%"), "/C:/Program Files/a%");
    }
}
