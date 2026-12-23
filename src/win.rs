//! The window on Windows: messages, the icon next to the clock, notifications and the mini window.
use crate::data::{self, Msg, Post, Worker, ICON};
use crate::gfx::{Gfx, Shared};
use crate::os::{self, WM_DATA};
use crate::{arg, date, firewall, settings, ui, update};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver};
use crate::ui::{Act, Ask, Page, Period, Ui};
use windows::Networking::Connectivity::{NetworkInformation, NetworkStatusChangedEventHandler};
use windows::core::{w, Result, BOOL, GUID, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U;
use windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::NetworkManagement::IpHelper::{ConvertInterfaceGuidToLuid, GetIfEntry2, MIB_IF_ROW2};
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{CallNtPowerInformation, SystemExecutionState};
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const LIVE: usize = 1;
const REFRESH: usize = 2;
const GROW: usize = 3;
const TEST: usize = 4;
const TOTALS: usize = 5;
const NET: usize = 6;
const WM_NET: u32 = WM_APP + 4;
const WM_RESTART: u32 = WM_APP + 5;
/// Open the new version once this one's window is gone.
static RESTART: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const WM_EXPORT: u32 = WM_APP + 2;
const WM_TRAY: u32 = WM_APP + 3;
/// Sent by Windows when the taskbar restarts and has lost our icon.
static TASKBAR: AtomicU32 = AtomicU32::new(0);

struct State {
    ui: Ui,
    window: HWND,
    post: Post,
    msgs: Receiver<data::Msg>,
    shared: Shared,
    target: Option<(ID2D1HwndRenderTarget, Gfx)>,
    scale: f32,
    grow_from: i64,
    animate: bool,
    /// Milliseconds between pictures while something moves; 0 at rest.
    pace: u32,
    theme: Option<bool>,
    tip: String,
    minimized: bool,
    mini: Option<(HWND, ID2D1HwndRenderTarget, Gfx)>,
    away: bool,
    minutes: u32,
    demo: bool,
    leaving: bool,
    started: i64,
    test: Option<(PathBuf, u32)>,
}

thread_local!(static STATE: RefCell<Option<State>> = const { RefCell::new(None) });

fn windows_is_dark() -> bool {
    let (mut v, mut n) = (1u32, 4u32);
    unsafe { let _ = RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as _), Some(&mut n)); }
    v == 0
}

fn counters(adapter: Option<GUID>) -> Option<(u64, u64)> {
    unsafe {
        let mut row: MIB_IF_ROW2 = std::mem::zeroed();
        if ConvertInterfaceGuidToLuid(&adapter?, &mut row.InterfaceLuid).0 != 0 || GetIfEntry2(&mut row).0 != 0 { return None }
        Some((row.InOctets, row.OutOctets))
    }
}

/// Set when the next paint is for the sidebar alone, unless FULL is set too.
static SIDE: AtomicBool = AtomicBool::new(false);
/// Set when the next paint must cover the whole window, not just the speed card.
static FULL: AtomicBool = AtomicBool::new(true);

fn redraw(h: HWND) { FULL.store(true, Relaxed); unsafe { let _ = InvalidateRect(Some(h), None, false); } }

fn dark_frame(h: HWND, dark: bool) {
    unsafe {
        let (on, round) = (BOOL::from(dark), DWMWCP_ROUND);
        let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
        let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4);
    }
}

impl State {
    fn point(&self, l: LPARAM) -> (f32, f32) { ((l.0 & 0xffff) as i16 as f32 / self.scale, ((l.0 >> 16) & 0xffff) as i16 as f32 / self.scale) }

    fn paint(&mut self, h: HWND) -> Result<()> {
        unsafe {
            let mut r = RECT::default();
            GetClientRect(h, &mut r)?;
            if IsIconic(h).as_bool() || r.right < 64 || r.bottom < 64 { return Ok(()) } // minimized: nothing to draw
            // Too small a window for the layout? Then draw it a little smaller instead of cutting it off.
            let dpi = GetDpiForWindow(h).max(96) as f32 / 96.0;
            self.scale = dpi.min(r.right as f32 / 1020.0).min(r.bottom as f32 / 600.0);
            let (w, t) = (r.right as u32, r.bottom as u32);
            let mut full = FULL.swap(false, Relaxed);
            if self.target.is_none() { full = true; self.target = Some(self.shared.window(h, w, t)?) }
            let (hw, g) = self.target.as_ref().unwrap();
            let now = hw.GetPixelSize();
            if now.width != w || now.height != t { full = true; hw.Resize(&D2D_SIZE_U { width: w, height: t })? }
            g.rt.SetDpi(96.0 * self.scale, 96.0 * self.scale);
            g.rt.BeginDraw();
            let side = SIDE.swap(false, Relaxed) && !full && self.ui.focus.is_none();
            if full { self.ui.draw(&self.shared, g, w as f32 / self.scale, t as f32 / self.scale) }
            else if side { self.ui.draw_side_only(&self.shared, g, t as f32 / self.scale) }
            else { self.ui.draw_speed(&self.shared, g) }
            if g.rt.EndDraw(None, None).is_err() { self.target = None; redraw(h) }
            if full || side { self.set_pace(h, if self.ui.grow > 0.0 && self.ui.grow < 1.0 { 16 } else { self.ui.motion.borrow().pace() }) }
        }
        Ok(())
    }

    /// Keeps the picture timer going only while something moves.
    fn set_pace(&mut self, h: HWND, ms: u32) {
        if ms == self.pace { return }
        self.pace = ms;
        unsafe { if ms == 0 { let _ = KillTimer(Some(h), GROW); } else { SetTimer(Some(h), GROW, ms, None); } }
    }

    fn is_dark(&self) -> bool { self.theme.or(self.ui.settings.theme()).unwrap_or_else(windows_is_dark) }

    fn notify(&mut self, h: HWND) {
        if self.test.is_some() { return }
        let tip = self.ui.tip();
        if tip != self.tip { tray(h, NIM_MODIFY, &tip, None); self.tip = tip }
        let list = self.ui.alerts();
        if !list.is_empty() { self.toast(h, "Data limit", &list.join("\n")) }
        if let Some(n) = self.ui.update_due() { self.toast(h, "Data Usage update", &n) }
        if let Some(n) = self.ui.left_note() { self.toast(h, "Data Usage is ready", &n) }
        if let Some(n) = self.ui.weekly_note() { self.toast(h, "Weekly summary", &n) }
    }
    fn toast(&self, h: HWND, title: &str, text: &str) { if self.test.is_none() { tray(h, NIM_MODIFY, &self.tip, Some((title, text))) } }

    /// Asks GitHub for the newest version and downloads it, on its own thread.
    fn check_update(&self) {
        let post = self.post.clone();
        std::thread::spawn(move || update::check(|n| post.send(Msg::Update(n))));
    }

    /// Opens or closes the mini speed window to match the setting.
    fn sync_mini(&mut self) {
        let want = self.ui.settings.on("mini", false) && self.test.is_none();
        match (&self.mini, want) {
            (None, true) => self.mini = open_mini(&self.shared, self.ui.settings.get("miniPos")).ok(),
            (Some(m), false) => { let w = m.0; self.mini = None; unsafe { let _ = DestroyWindow(w); } }
            _ => {}
        }
    }

    fn paint_mini(&mut self) {
        let Some((h, hw, g)) = &self.mini else { return };
        unsafe {
            let mut r = RECT::default();
            let _ = GetClientRect(*h, &mut r);
            let k = GetDpiForWindow(*h).max(96) as f32;
            let _ = hw.Resize(&D2D_SIZE_U { width: r.right as u32, height: r.bottom as u32 });
            g.rt.SetDpi(k, k);
            g.rt.BeginDraw();
            self.ui.draw_mini(&self.shared, g, r.right as f32 * 96.0 / k, r.bottom as f32 * 96.0 / k);
            if g.rt.EndDraw(None, None).is_err() { let w = *h; self.mini = None; let _ = DestroyWindow(w); }
        }
    }

    /// Tells the reader when nobody has touched the PC for a while, and when someone is back.
    fn watch_idle(&mut self) {
        let quiet = idle_seconds();
        let gone = quiet >= 300 && (self.away || !playing_video());
        if gone != self.away { self.away = gone; self.ui.away(gone) }
    }

    /// Starts the graph animation if a new view was asked for.
    fn after(&mut self, h: HWND) {
        if self.ui.grow == 0.0 && self.ui.ready() {
            if self.animate { self.grow_from = date::now(); self.ui.grow = 0.001 } else { self.ui.grow = 1.0 }
        }
        redraw(h);
    }

    fn picture(&mut self, file: &Path) -> Result<()> {
        unsafe {
            let (w, h) = (1220, 800);
            let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let b = f.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
            let g = self.shared.image(&b)?;
            g.rt.BeginDraw();
            self.ui.draw(&self.shared, &g, w as f32, h as f32);
            g.rt.EndDraw(None, None)?;
            let s = f.CreateStream()?;
            s.InitializeFromFilename(&HSTRING::from(file), GENERIC_WRITE.0)?;
            let e = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            e.Initialize(&s, WICBitmapEncoderNoCache)?;
            let mut fr = None;
            e.CreateNewFrame(&mut fr, std::ptr::null_mut())?;
            let fr = fr.unwrap();
            fr.Initialize(None)?;
            fr.SetSize(w, h)?;
            let mut pf = GUID_WICPixelFormat32bppBGRA;
            fr.SetPixelFormat(&mut pf)?;
            fr.WriteSource(&b, std::ptr::null())?;
            fr.Commit()?;
            e.Commit()
        }
    }

    /// `--test <folder>`: saves pictures and the numbers read, without showing a window.
    fn test_step(&mut self) -> bool {
        let Some((dir, step)) = self.test.clone() else { return false };
        if step == 0 && !self.ui.loaded { return false }
        self.ui.grow = 1.0;
        let say = |f: &str, t: String| { let _ = std::fs::write(dir.join(f), t); };
        match step {
            0 => {
                let mut t = String::new();
                for a in &self.ui.apps { t += &format!("app\t{}\t{}\n", a.name, a.use_.0 + a.use_.1) }
                for n in &self.ui.snap.nets { t += &format!("net\t{}\t{}\n", n.0, n.1.range(date::today() - 29..).map(|b| b.1 .0 + b.1 .1).sum::<u64>()) }
                say("time.txt", format!("{:.1} s to load", (date::now() - self.started) as f64 / 1e7));
                say("dump.txt", t);
                let _ = self.picture(&dir.join("main.png"));
                self.ui.run(Act::Table);
                self.ui.run(Act::Limit);
                let _ = self.picture(&dir.join("form.png"));
                self.ui.run(Act::Limit);
                self.ui.run(Act::Table);
                self.ui.run(Act::Page(Page::Settings));
                let _ = self.picture(&dir.join("settings.png"));
                self.ui.run(Act::Page(Page::Overview));
                self.ui.run(Act::Field(ui::SEARCH));
                "we".chars().for_each(|c| self.ui.typed(c));
                let _ = self.picture(&dir.join("search.png"));
                self.ui.run(Act::ClearSearch);
                say("export.csv", self.ui.csv().1);
                if let Some(n) = self.ui.apps.get(1).map(|a| a.name.clone()) { self.ui.run(Act::App(n)); }
                self.ui.mouse = (560.0, 420.0);
            }
            6.. if self.ui.detail_ready() || step >= 60 => {
                if self.ui.page == Page::Overview {
                    if let Err(e) = self.picture(&dir.join("detail.png")) { say("error.txt", e.to_string()) }
                    self.ui.run(Act::Page(Page::Insights));
                } else if self.ui.insights_ready() || step >= 90 {
                    self.ui.mouse = (840.0, 590.0);
                    let _ = self.picture(&dir.join("insights.png"));
                    return true;
                }
            }
            _ => {}
        }
        self.test = Some((dir, step + 1));
        false
    }
}

fn put(to: &mut [u16], s: &str) {
    let n = to.len() - 1;
    for (a, b) in to[..n].iter_mut().zip(s.encode_utf16()) { *a = b }
}

/// Adds, changes or removes the icon next to the clock.
fn tray(h: HWND, op: NOTIFY_ICON_MESSAGE, tip: &str, alert: Option<(&str, &str)>) {
    unsafe {
        let mut n = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP, uCallbackMessage: WM_TRAY, ..Default::default() };
        if let Ok(m) = GetModuleHandleW(None) {
            let px = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(h).max(96));
            n.hIcon = LoadImageW(Some(m.into()), windows::core::PCWSTR(1 as _), IMAGE_ICON, px, px, LR_SHARED).map(|i| HICON(i.0)).unwrap_or_default();
        }
        put(&mut n.szTip, tip);
        if let Some((title, a)) = alert {
            n.uFlags |= NIF_INFO;
            n.dwInfoFlags = NIIF_NONE;
            put(&mut n.szInfoTitle, title);
            put(&mut n.szInfo, a);
        }
        let _ = Shell_NotifyIconW(op, &n);
    }
}

const RUN: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

fn run_line() -> HSTRING { HSTRING::from(format!("\"{}\" --tray", std::env::current_exe().unwrap_or_default().display())) }

fn starts_with_windows() -> bool {
    let mut buf = [0u16; 600];
    let mut n = size_of_val(&buf) as u32;
    let ok = unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, w!("DataUsage"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as _), Some(&mut n)) }.0 == 0;
    ok && String::from_utf16_lossy(&buf[..(n as usize / 2).saturating_sub(1)]) == run_line().to_string_lossy()
}

fn start_with_windows(on: bool) -> Result<()> {
    unsafe {
        if on {
            let v: Vec<u16> = run_line().iter().copied().chain([0]).collect();
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN, w!("DataUsage"), REG_SZ.0, Some(v.as_ptr() as _), v.len() as u32 * 2).ok()
        } else if starts_with_windows() { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("DataUsage")).ok() } else { Ok(()) }
    }
}

fn idle_seconds() -> u32 {
    let mut i = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe { if GetLastInputInfo(&mut i).as_bool() { GetTickCount().wrapping_sub(i.dwTime) / 1000 } else { 0 } }
}

/// Video players ask Windows to keep the screen on, so someone is probably watching.
fn playing_video() -> bool {
    let mut s = 0u32;
    let r = unsafe { CallNtPowerInformation(SystemExecutionState, None, 0, Some(&mut s as *mut u32 as _), 4) };
    r.0 == 0 && s & 2 != 0
}

fn open_mini(shared: &Shared, pos: Option<&str>) -> Result<(HWND, ID2D1HwndRenderTarget, Gfx)> {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = w!("DataUsageMini");
        // Registering it again just fails, which is fine.
        RegisterClassW(&WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(mini_proc), hInstance: inst, lpszClassName: class, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() });
        let mut a = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut a as *mut _ as _), Default::default())?;
        let at = pos.and_then(|p| p.split_once(',')).and_then(|(x, y)| Some(POINT { x: x.parse().ok()?, y: y.parse().ok()? }))
            .filter(|p| !MonitorFromPoint(POINT { x: p.x + 20, y: p.y + 20 }, MONITOR_DEFAULTTONULL).is_invalid());
        let start = at.unwrap_or(POINT { x: a.right - 40, y: a.top + 40 });
        let h = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class, w!("Data Usage speed"), WS_POPUP, start.x, start.y, 10, 10, None, None, Some(inst), None)?;
        let k = GetDpiForWindow(h).max(96) as f32 / 96.0;
        let (w, t) = ((222.0 * k) as i32, (56.0 * k) as i32);
        let x = if at.is_some() { start.x } else { a.right - w - 16 };
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4);
        SetWindowPos(h, Some(HWND_TOPMOST), x, if at.is_some() { start.y } else { a.top + 16 }, w, t, SWP_NOACTIVATE | SWP_SHOWWINDOW)?;
        let (hw, g) = shared.window(h, w as u32, t as u32)?;
        Ok((h, hw, g))
    }
}

extern "system" fn mini_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let with = |f: &mut dyn FnMut(&mut State)| STATE.with(|s| if let Ok(mut s) = s.try_borrow_mut() { if let Some(s) = s.as_mut() { f(s) } });
    unsafe {
        match m {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(h, &mut ps);
                with(&mut |s| s.paint_mini());
                let _ = EndPaint(h, &ps);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_NCHITTEST => return LRESULT(HTCAPTION as isize), // the whole window can be dragged
            WM_NCLBUTTONDBLCLK => {
                let mut main = None;
                with(&mut |s| main = Some(s.window));
                if let Some(w) = main { show(w) } // outside the borrow: showing it draws it
            }
            WM_NCRBUTTONUP => with(&mut |s| { let _ = s.ui.settings.set("mini", Some("0".into())); s.sync_mini() }),
            WM_EXITSIZEMOVE => {
                let mut r = RECT::default();
                let _ = GetWindowRect(h, &mut r);
                with(&mut |s| { let _ = s.ui.settings.set("miniPos", Some(format!("{},{}", r.left, r.top))); });
            }
            WM_DPICHANGED => {
                let r = *(lp.0 as *const RECT);
                let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                let _ = InvalidateRect(Some(h), None, false);
            }
            _ => return DefWindowProcW(h, m, wp, lp),
        }
        LRESULT(0)
    }
}

fn set_refresh(h: HWND, secs: u32) { unsafe { if secs == 0 { let _ = KillTimer(Some(h), REFRESH); } else { SetTimer(Some(h), REFRESH, secs * 1000, None); } } }

fn shown(h: HWND) -> bool { unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() } }

fn show(h: HWND) {
    unsafe {
        let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
        let _ = SetForegroundWindow(h);
    }
}

fn menu(h: HWND) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(m, MF_STRING, 1, w!("Open Data Usage"));
        let _ = AppendMenuW(m, MF_STRING, 3, w!("Mini speed window"));
        let _ = AppendMenuW(m, MF_STRING, 2, w!("Exit"));
        let _ = SetMenuDefaultItem(m, 1, 0);
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(h); // or the menu wouldn't close when clicking elsewhere
        let pick = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, None, h, None).0;
        let _ = DestroyMenu(m);
        match pick { 1 => show(h), 3 => { let _ = PostMessageW(Some(h), WM_HOTKEY, WPARAM(1), LPARAM(0)); } 2 => { let _ = DestroyWindow(h); } _ => {} }
    }
}

/// Asks where to save the current view. Ok(None) means the person cancelled.
fn export(h: HWND, name: &str, text: &str) -> std::result::Result<Option<String>, String> {
    let path = unsafe {
        let pick = || -> Result<Option<String>> {
            let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
            d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Spreadsheet (CSV)"), pszSpec: w!("*.csv") }])?;
            d.SetDefaultExtension(w!("csv"))?;
            d.SetFileName(&HSTRING::from(name))?;
            if let Err(e) = d.Show(Some(h)) { return if e.code() == ERROR_CANCELLED.to_hresult() { Ok(None) } else { Err(e) } }
            let p = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as _));
            Ok(Some(s))
        };
        pick().map_err(|e| e.message().to_string())?
    };
    let Some(p) = path else { return Ok(None) };
    std::fs::write(&p, text).map_err(|e| e.to_string())?;
    Ok(Some(p))
}

fn ask(st: &mut State, h: HWND, a: Ask) {
    // Posted, not called: these come back into the window procedure.
    let sys = |c: u32| unsafe { let _ = PostMessageW(Some(h), WM_SYSCOMMAND, WPARAM(c as usize), LPARAM(0)); };
    match a {
        Ask::Nothing => {}
        Ask::Changed => {
            set_refresh(h, st.ui.settings.refresh());
            st.ui.dark = st.is_dark();
            dark_frame(h, st.ui.dark);
            st.sync_mini();
        }
        // Hidden next to the clock, whatever the closing setting says, until it is opened again.
        Ask::Leave => { st.ui.left = true; unsafe { let _ = ShowWindowAsync(h, SW_HIDE); } }
        Ask::CheckUpdate => st.check_update(),
        Ask::Restart => { let post = st.post.clone(); std::thread::spawn(move || post.send(Msg::Update(update::install()))); }
        Ask::GetUpdate => unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(update::PAGE), None, None, SW_SHOWNORMAL); },
        Ask::Block(on, paths) => {
            let post = st.post.clone();
            std::thread::spawn(move || {
                let note = match firewall::ask(on, &paths) {
                    Ok(true) => String::new(),
                    Ok(false) => "Nothing was changed, because Windows didn't get your permission.".into(),
                    Err(e) => format!("Couldn't change Windows Firewall: {}", e.message()),
                };
                post.send(Msg::Blocked(firewall::list().ok(), note));
            });
        }
        Ask::Folder => {
            let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(HSTRING::from));
            if let Some(d) = dir { unsafe { ShellExecuteW(None, w!("open"), &d, None, None, SW_SHOWNORMAL); } }
        }
        Ask::Startup => {
            let on = !st.ui.startup;
            if st.demo { st.ui.startup = on; return }
            st.ui.help = start_with_windows(on).err().map_or(String::new(), |e| format!("Couldn't change this: {}", e.message()));
            st.ui.startup = starts_with_windows();
            if st.ui.startup { let _ = st.ui.settings.set("tray", Some("1".into())); }
        }
        // Posted, so the dialog's own message loop runs while nothing here is borrowed.
        Ask::Export => unsafe { let _ = PostMessageW(Some(h), WM_EXPORT, WPARAM(0), LPARAM(0)); },
        Ask::WinSettings => unsafe { ShellExecuteW(None, w!("open"), w!("ms-settings:datausage"), None, None, SW_SHOWNORMAL); },
        Ask::Min => sys(SC_MINIMIZE),
        Ask::Max => sys(if unsafe { IsZoomed(h) }.as_bool() { SC_RESTORE } else { SC_MAXIMIZE }),
        Ask::Close => sys(SC_CLOSE),
    }
}

fn handle(st: &mut State, h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let done = Some(LRESULT(0));
    match m {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe { BeginPaint(h, &mut ps); }
            let _ = st.paint(h);
            unsafe { let _ = EndPaint(h, &ps); }
            done
        }
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_DATA => {
            while let Ok(x) = st.msgs.try_recv() { st.ui.receive(x) }
            if st.ui.export_due() { ask(st, h, Ask::Export) }
            if st.ui.restart { unsafe { let _ = PostMessageW(Some(h), WM_RESTART, WPARAM(0), LPARAM(0)); } }
            st.notify(h);
            st.after(h);
            done
        }
        WM_HOTKEY => {
            let on = !st.ui.settings.on("mini", false);
            let _ = st.ui.settings.set("mini", Some(if on { "1" } else { "0" }.into()));
            st.sync_mini();
            redraw(h);
            done
        }
        // The connection changed. Windows says so several times in a row, so wait for it to settle.
        WM_NET => { unsafe { SetTimer(Some(h), NET, 1500, None); } done }
        WM_SHOWWINDOW => {
            // Hidden next to the clock: let go of the picture memory, and catch up when shown again.
            if wp.0 != 0 { st.ui.left = false }
            if wp.0 == 0 { st.target = None } else if st.ui.settings.refresh() > 0 { st.ui.auto() }
            None
        }
        WM_TIMER => {
            match wp.0 {
                LIVE => {
                    if st.ui.second() { redraw(h) }
                    if !st.demo {
                        let c = counters(st.ui.snap.adapter);
                        if let Some(n) = st.ui.tick(c) { st.toast(h, "Hotspot", &n) }
                        st.watch_idle();
                    }
                    if let Some(m) = &st.mini { unsafe { let _ = InvalidateRect(Some(m.0), None, false); } }
                    if !unsafe { IsIconic(h) }.as_bool() { unsafe { let _ = InvalidateRect(Some(h), None, false); } }
                }
                REFRESH => if shown(h) { st.ui.auto() },
                TOTALS => {
                    st.minutes += 1;
                    if st.minutes % 1440 == 0 && !st.demo && st.test.is_none() && st.ui.settings.on("updates", true) { st.check_update() }
                    // With automatic refresh off, limits still need looking after while the window is open.
                    let alone = !shown(h) || st.ui.settings.refresh() == 0 && st.ui.settings.on("alerts", true) && !st.ui.settings.limits().is_empty();
                    if alone && st.test.is_none() && (st.mini.is_some() || st.minutes % 5 == 0) { st.ui.check_totals() }
                }
                NET => { unsafe { let _ = KillTimer(Some(h), NET); } st.ui.check_totals() }
                GROW => {
                    let growing = st.ui.grow > 0.0 && st.ui.grow < 1.0;
                    if growing { st.ui.grow = ((date::now() - st.grow_from) as f32 / 10_000.0 / ui::GROW_MS).clamp(0.001, 1.0) }
                    if !shown(h) { st.set_pace(h, 0) }
                    else if !growing && st.ui.focus.is_none() && st.ui.motion.borrow().side_only(date::now()) { SIDE.store(true, Relaxed); unsafe { let _ = InvalidateRect(Some(h), None, false); } }
                    else { redraw(h) }
                }
                TEST => if st.test_step() { unsafe { PostQuitMessage(0) } },
                _ => {}
            }
            done
        }
        WM_MOUSEMOVE => {
            let p = st.point(lp);
            if !st.leaving {
                st.leaving = true;
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                unsafe { let _ = TrackMouseEvent(&mut t); }
            }
            let old = st.ui.mouse;
            st.ui.mouse = p;
            if st.ui.dragging(p.1) || st.ui.hit(old) != st.ui.hit(p) || st.ui.cell(p) != st.ui.cell(old) { redraw(h) }
            done
        }
        WM_SETFOCUS | WM_KILLFOCUS => { st.ui.active = m == WM_SETFOCUS; redraw(h); None }
        WM_MOUSELEAVE => { st.leaving = false; st.ui.mouse = (-1.0, -1.0); redraw(h); done }
        WM_LBUTTONDOWN => {
            let p = st.point(lp);
            if st.ui.press(p) { unsafe { SetCapture(h); } } else { let a = st.ui.click(p); ask(st, h, a) }
            st.after(h);
            done
        }
        WM_LBUTTONUP => { st.ui.release(); unsafe { let _ = ReleaseCapture(); } redraw(h); done }
        WM_MOUSEWHEEL => { st.ui.wheel(-((wp.0 >> 16) as i16 as f32) / 120.0 * 60.0); redraw(h); done }
        WM_KEYDOWN => {
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            match VIRTUAL_KEY(wp.0 as u16) {
                VK_TAB => st.ui.tab(shift),
                VK_RETURN => { let a = st.ui.enter(); ask(st, h, a) }
                VK_F5 => st.ui.load(true),
                VK_F if unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 && st.ui.page == Page::Overview => { st.ui.run(Act::Field(ui::SEARCH)); }
                VK_ESCAPE => { st.ui.run(if st.ui.limit_is_open() { Act::Limit } else if st.ui.page == Page::Overview { Act::ClearSearch } else { Act::Page(Page::Overview) }); }
                VK_DOWN => st.ui.scroll(2, 40.0),
                VK_UP => st.ui.scroll(2, -40.0),
                VK_NEXT => st.ui.scroll(1, 300.0),
                VK_PRIOR => st.ui.scroll(1, -300.0),
                _ => return None,
            }
            st.after(h);
            done
        }
        WM_CHAR => { if let Some(c) = char::from_u32(wp.0 as u32) { st.ui.typed(c) } redraw(h); done }
        WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => {
            let c = if st.ui.hit(st.ui.mouse).is_some() { IDC_HAND } else { IDC_ARROW };
            unsafe { SetCursor(LoadCursorW(None, c).ok()); }
            Some(LRESULT(1))
        }
        WM_SIZE => { 
            let small = wp.0 as u32 == SIZE_MINIMIZED;
            if st.minimized && !small && st.ui.settings.refresh() > 0 { st.ui.auto() }
            st.minimized = small;
            st.ui.maximized = wp.0 as u32 == SIZE_MAXIMIZED;
            redraw(h);
            done
        }
        WM_DPICHANGED => {
            st.scale = (wp.0 & 0xffff) as f32 / 96.0;
            let r = unsafe { *(lp.0 as *const RECT) };
            // Resizing re-enters this procedure, so let it happen after this call.
            unsafe { let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS); }
            redraw(h);
            done
        }
        WM_SETTINGCHANGE => {
            st.ui.dark = st.is_dark();
            dark_frame(h, st.ui.dark);
            redraw(h);
            None
        }
        WM_NCHITTEST => {
            let mut p = POINT { x: (lp.0 & 0xffff) as i16 as i32, y: ((lp.0 >> 16) & 0xffff) as i16 as i32 };
            let mut r = RECT::default();
            unsafe { let _ = ScreenToClient(h, &mut p); let _ = GetClientRect(h, &mut r); }
            let e = (6.0 * st.scale) as i32;
            if !st.ui.maximized {
                let (l, t, rt, b) = (p.x < e, p.y < e, p.x >= r.right - e, p.y >= r.bottom - e);
                let hit = match (l, t, rt, b) {
                    (true, true, ..) => HTTOPLEFT, (_, true, true, _) => HTTOPRIGHT, (true, _, _, true) => HTBOTTOMLEFT, (_, _, true, true) => HTBOTTOMRIGHT,
                    (true, ..) => HTLEFT, (_, true, ..) => HTTOP, (_, _, true, _) => HTRIGHT, (.., true) => HTBOTTOM, _ => 0,
                };
                if hit != 0 { return Some(LRESULT(hit as isize)) }
            }
            let q = (p.x as f32 / st.scale, p.y as f32 / st.scale);
            Some(LRESULT(if q.1 < ui::CAPTION && st.ui.hit(q).is_none() { HTCAPTION } else { HTCLIENT } as isize))
        }
        _ => None,
    }
}

extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            // The whole window is ours to draw; a maximized window hangs over the screen edge, so pull it in.
            WM_NCCALCSIZE if wp.0 != 0 => {
                if IsZoomed(h).as_bool() {
                    let dpi = GetDpiForWindow(h);
                    let x = GetSystemMetricsForDpi(SM_CXFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let y = GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let r = &mut (*(lp.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
                    r.left += x; r.right -= x; r.top += y; r.bottom -= y;
                }
                return LRESULT(0);
            }
            WM_GETMINMAXINFO => {
                let s = GetDpiForWindow(h).max(96) as f32 / 96.0;
                (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: (760.0 * s) as i32, y: (450.0 * s) as i32 };
                return LRESULT(0);
            }
            WM_CLOSE => {
                let keep = STATE.with(|s| s.try_borrow().is_ok_and(|s| s.as_ref().is_some_and(|s| s.ui.settings.on("tray", false) || s.mini.is_some())));
                if keep { let _ = ShowWindow(h, SW_HIDE); } else { let _ = DestroyWindow(h); }
                return LRESULT(0);
            }
            WM_RESTART => { RESTART.store(true, Relaxed); let _ = DestroyWindow(h); return LRESULT(0) }
            WM_TRAY => {
                match lp.0 as u32 { WM_LBUTTONUP | NIN_BALLOONUSERCLICK => show(h), WM_RBUTTONUP => menu(h), _ => {} }
                return LRESULT(0);
            }
            WM_EXPORT => {
                let Some((name, text)) = STATE.with(|s| s.try_borrow().ok().and_then(|s| s.as_ref().map(|s| s.ui.csv()))) else { return LRESULT(0) };
                let said = match export(h, &name, &text) { Ok(None) => return LRESULT(0), Ok(Some(p)) => format!("Saved to {p}"), Err(e) => format!("Couldn't save: {e}") };
                STATE.with(|s| if let Ok(mut s) = s.try_borrow_mut() { if let Some(s) = s.as_mut() { s.ui.say(said) } });
                redraw(h);
                return LRESULT(0);
            }
            _ if m != 0 && m == TASKBAR.load(Relaxed) => { tray(h, NIM_ADD, "Data Usage", None); return LRESULT(0) }
            WM_DESTROY => { tray(h, NIM_DELETE, "", None); PostQuitMessage(0); return LRESULT(0) }
            _ => {}
        }
        let r = STATE.with(|s| match s.try_borrow_mut() { Ok(mut s) => s.as_mut().and_then(|s| handle(s, h, m, wp, lp)), Err(_) => None });
        r.unwrap_or_else(|| DefWindowProcW(h, m, wp, lp))
    }
}

fn start() -> Result<()> {
    let demo = std::env::args().any(|a| a == "--demo");
    let slow = demo && std::env::args().any(|a| a == "--slow");
    let in_tray = std::env::args().any(|a| a == "--tray");
    let test = arg("--test").map(PathBuf::from);
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let class = w!("DataUsageWindow");
        if !demo && test.is_none() {
            if let Ok(h) = FindWindowW(class, None) {
                if !in_tray { show(h) }
                return Ok(());
            }
        }
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: class, hCursor: LoadCursorW(None, IDC_ARROW)?, hIcon: LoadIconW(Some(inst), windows::core::PCWSTR(1 as _)).unwrap_or_default(), ..Default::default() };
        RegisterClassW(&wc);
        let h = CreateWindowExW(Default::default(), class, w!("Data Usage"), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, 1220, 800, None, None, Some(inst), None)?;
        let scale = GetDpiForWindow(h) as f32 / 96.0;
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
        let a = mi.rcWork;
        let (w, t) = (((1220.0 * scale) as i32).min(a.right - a.left), ((800.0 * scale) as i32).min(a.bottom - a.top));
        SetWindowPos(h, None, (a.left + a.right - w) / 2, (a.top + a.bottom - t) / 2, w, t, SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE)?;
        let _ = DwmExtendFrameIntoClientArea(h, &MARGINS { cyTopHeight: 1, ..Default::default() });

        let theme = arg("--theme").map(|t| t == "dark");
        // Demo runs never touch the saved settings.
        let path = std::env::current_exe().ok().map(|p| p.with_file_name("settings.txt"));
        let mut settings = settings::Settings::load(if demo { None } else { path });
        if demo { let _ = settings.set("limit:", Some("120".into())); }
        let dark = theme.or(settings.theme()).unwrap_or_else(windows_is_dark);
        dark_frame(h, dark);
        let (every, keep) = (settings.refresh(), settings.on("tray", false));
        let (out, msgs) = channel();
        let (cmds, inbox) = channel();
        let latest = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let main_post = Post { out, window: h.0 as usize };
        let (seen, known, post) = (latest.clone(), settings.networks(), main_post.clone());
        let saved = std::env::current_exe().ok().map(|p| p.with_file_name("history.txt"));
        std::thread::spawn(move || {
            let mut w = Worker::new(post, seen, demo, saved, known);
            w.slow = slow;
            w.run(inbox)
        });
        let mut ui = Ui::new(settings, dark, cmds, latest);
        ui.logo = logo(inst);
        ui.startup = !demo && starts_with_windows();
        ui.blink = match GetCaretBlinkTime() { 0 => 530, n => n };
        ui.period = match arg("--period").as_deref() { Some("today") => Period::Today, Some("7") => Period::Week, Some("cycle") => Period::Cycle, Some("last") => Period::Last, Some("all") => Period::All, _ => Period::Month };
        if let Some(n) = arg("--net") { ui.net = n }
        if demo { ui.demo_speeds() }
        let mut animate = BOOL(1);
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut animate as *mut _ as _), Default::default());
        ui.motion.borrow_mut().on = animate.as_bool() && test.is_none();
        ui.load(false);
        let hidden = test.is_some();
        let mut st = State { ui, msgs, shared: Shared::new()?, target: None, scale, grow_from: 0, animate: animate.as_bool(), pace: 0, theme, window: h, post: main_post.clone(), tip: String::new(), minimized: false, mini: None, away: false, minutes: 0, demo, leaving: false, started: date::now(), test: test.map(|t| (t, 0)) };
        st.after(h);
        STATE.with(|s| *s.borrow_mut() = Some(st));
        SetTimer(Some(h), LIVE, 1000, None);
        set_refresh(h, every);
        SetTimer(Some(h), TOTALS, 60_000, None);
        if hidden { SetTimer(Some(h), TEST, 500, None); } else {
            TASKBAR.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);
            tray(h, NIM_ADD, "Data Usage", None);
            let key = RegisterHotKey(Some(h), 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_N.0 as u32).is_ok();
            STATE.with(|s| if let Some(s) = s.borrow_mut().as_mut() { s.ui.hotkey = key; s.sync_mini() });
            if !demo {
                let look = STATE.with(|s| s.borrow().as_ref().is_some_and(|s| s.ui.settings.on("updates", true)));
                std::thread::spawn(move || {
                    if let Ok(b) = firewall::list() { main_post.send(Msg::Blocked(Some(b), String::new())) }
                    update::tidy();
                    // Being offline at the start is nothing to report.
                    if look { update::check(|n| if n != update::News::Unreachable { main_post.send(Msg::Update(n)) }) }
                });
                let to = h.0 as isize;
                // Kept for as long as the app runs; dropping it would stop the messages.
                std::mem::forget(NetworkInformation::NetworkStatusChanged(&NetworkStatusChangedEventHandler::new(move |_| PostMessageW(Some(HWND(to as _)), WM_NET, WPARAM(0), LPARAM(0)))));
            }
            if !(in_tray && keep) { let _ = ShowWindow(h, SW_SHOWNORMAL); }
        }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        STATE.with(|s| *s.borrow_mut() = None);
    }
    Ok(())
}

fn logo(inst: HINSTANCE) -> Option<std::sync::Arc<Vec<u8>>> {
    unsafe {
        let i = LoadImageW(Some(inst), windows::core::PCWSTR(1 as _), IMAGE_ICON, ICON as i32, ICON as i32, LR_DEFAULTCOLOR).ok()?;
        os::icon_pixels(HICON(i.0))
    }
}

pub fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == firewall::FLAG) {
        let ok = match args.get(1).map(String::as_str) { Some("block") => firewall::change(true, &args[2..]), Some("allow") => firewall::change(false, &args[2..]), _ => Err(E_INVALIDARG.into()) };
        std::process::exit(ok.map_or_else(|e| e.code().0, |_| 0));
    }
    let mut done = start();
    if RESTART.load(Relaxed) { done = update::restart().map_err(|e| e.into()) }
    if let Err(e) = done {
        unsafe { MessageBoxW(None, &HSTRING::from(format!("Data Usage couldn't start: {}", e.message())), w!("Data Usage"), MB_ICONERROR); }
    }
}
