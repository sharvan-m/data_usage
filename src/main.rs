#![windows_subsystem = "windows"]
mod data;
mod date;
mod gfx;
mod settings;
mod ui;

use data::{Worker, ICON, WM_DATA};
use gfx::{Gfx, Shared};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver};
use ui::{Act, Ask, Period, Ui};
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
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

const LIVE: usize = 1;
const REFRESH: usize = 2;
const GROW: usize = 3;
const TEST: usize = 4;

struct State {
    ui: Ui,
    msgs: Receiver<data::Msg>,
    shared: Shared,
    target: Option<(ID2D1HwndRenderTarget, Gfx)>,
    scale: f32,
    grow_from: i64,
    animate: bool,
    theme: Option<bool>,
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
            let (w, t) = (r.right as u32, r.bottom as u32);
            let mut full = FULL.swap(false, Relaxed);
            if self.target.is_none() { full = true; self.target = Some(self.shared.window(h, w, t)?) }
            let (hw, g) = self.target.as_ref().unwrap();
            let now = hw.GetPixelSize();
            if now.width != w || now.height != t { full = true; hw.Resize(&D2D_SIZE_U { width: w, height: t })? }
            g.rt.SetDpi(96.0 * self.scale, 96.0 * self.scale);
            g.rt.BeginDraw();
            if full { self.ui.draw(&self.shared, g, w as f32 / self.scale, t as f32 / self.scale) } else { self.ui.draw_speed(&self.shared, g) }
            if g.rt.EndDraw(None, None).is_err() { self.target = None; redraw(h) }
        }
        Ok(())
    }

    /// Starts the graph animation if a new view was asked for.
    fn after(&mut self, h: HWND) {
        if self.ui.grow == 0.0 && self.ui.ready() {
            if self.animate { self.grow_from = date::now(); self.ui.grow = 0.001; unsafe { SetTimer(Some(h), GROW, 16, None); } } else { self.ui.grow = 1.0 }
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
                if let Some(n) = self.ui.apps.get(1).map(|a| a.name.clone()) { self.ui.run(Act::App(n)); }
                self.ui.mouse = (560.0, 420.0);
            }
            6.. if self.ui.detail_ready() || step >= 60 => { if let Err(e) = self.picture(&dir.join("detail.png")) { say("error.txt", e.to_string()) } return true }
            _ => {}
        }
        self.test = Some((dir, step + 1));
        false
    }
}

fn ask(h: HWND, a: Ask) {
    // Posted, not called: these come back into the window procedure.
    let sys = |c: u32| unsafe { let _ = PostMessageW(Some(h), WM_SYSCOMMAND, WPARAM(c as usize), LPARAM(0)); };
    match a {
        Ask::Nothing => {}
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
            st.after(h);
            done
        }
        WM_TIMER => {
            match wp.0 {
                LIVE => {
                    if !st.demo { let c = counters(st.ui.snap.adapter); st.ui.tick(c) }
                    if !unsafe { IsIconic(h) }.as_bool() { unsafe { let _ = InvalidateRect(Some(h), None, false); } }
                }
                REFRESH => if !unsafe { IsIconic(h) }.as_bool() { st.ui.load(true) },
                GROW => {
                    st.ui.grow = ((date::now() - st.grow_from) as f32 / 10_000.0 / ui::GROW_MS).max(0.001);
                    if st.ui.grow >= 1.0 { unsafe { let _ = KillTimer(Some(h), GROW); } }
                    redraw(h);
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
            if st.ui.dragging(p.1) || st.ui.hit(old) != st.ui.hit(p) || st.ui.in_chart(p) || st.ui.in_chart(old) { redraw(h) }
            done
        }
        WM_MOUSELEAVE => { st.leaving = false; st.ui.mouse = (-1.0, -1.0); redraw(h); done }
        WM_LBUTTONDOWN => {
            let p = st.point(lp);
            if st.ui.press(p) { unsafe { SetCapture(h); } } else { let a = st.ui.click(p); ask(h, a) }
            st.after(h);
            done
        }
        WM_LBUTTONUP => { st.ui.release(); unsafe { let _ = ReleaseCapture(); } redraw(h); done }
        WM_MOUSEWHEEL => { st.ui.wheel(-((wp.0 >> 16) as i16 as f32) / 120.0 * 60.0); redraw(h); done }
        WM_KEYDOWN => {
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            match VIRTUAL_KEY(wp.0 as u16) {
                VK_TAB => st.ui.tab(shift),
                VK_RETURN => { let a = st.ui.enter(); ask(h, a) }
                VK_F5 => st.ui.load(true),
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
        WM_SIZE => { st.ui.maximized = wp.0 as u32 == SIZE_MAXIMIZED; redraw(h); done }
        WM_DPICHANGED => {
            st.scale = (wp.0 & 0xffff) as f32 / 96.0;
            let r = unsafe { *(lp.0 as *const RECT) };
            // Resizing re-enters this procedure, so let it happen after this call.
            unsafe { let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS); }
            redraw(h);
            done
        }
        WM_SETTINGCHANGE => {
            st.ui.dark = st.theme.unwrap_or_else(windows_is_dark);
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
                (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: (1020.0 * s) as i32, y: (600.0 * s) as i32 };
                return LRESULT(0);
            }
            WM_DESTROY => { PostQuitMessage(0); return LRESULT(0) }
            _ => {}
        }
        let r = STATE.with(|s| match s.try_borrow_mut() { Ok(mut s) => s.as_mut().and_then(|s| handle(s, h, m, wp, lp)), Err(_) => None });
        r.unwrap_or_else(|| DefWindowProcW(h, m, wp, lp))
    }
}

fn arg(name: &str) -> Option<String> {
    let mut a = std::env::args().skip_while(|a| a != name);
    a.next().and_then(|_| a.next())
}

fn start() -> Result<()> {
    let demo = std::env::args().any(|a| a == "--demo");
    let test = arg("--test").map(PathBuf::from);
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let class = w!("DataUsageWindow");
        if !demo && test.is_none() {
            if let Ok(h) = FindWindowW(class, None) {
                if IsIconic(h).as_bool() { let _ = ShowWindow(h, SW_RESTORE); }
                let _ = SetForegroundWindow(h);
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
        let dark = theme.unwrap_or_else(windows_is_dark);
        dark_frame(h, dark);
        // Demo runs never touch the saved settings.
        let path = std::env::current_exe().ok().map(|p| p.with_file_name("settings.txt"));
        let mut settings = settings::Settings::load(if demo { None } else { path });
        if demo { let _ = settings.set("limit:", Some("120".into())); }
        let (out, msgs) = channel();
        let (cmds, inbox) = channel();
        let latest = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let worker = Worker { out, window: h.0 as usize, latest: latest.clone(), known: settings.networks(), demo, profiles: Default::default(), active: vec![], days: Default::default(), apps: Default::default(), infos: Default::default() };
        std::thread::spawn(move || worker.run(inbox));
        let mut ui = Ui::new(settings, dark, cmds, latest);
        ui.logo = logo(inst);
        ui.period = match arg("--period").as_deref() { Some("today") => Period::Today, Some("7") => Period::Week, Some("cycle") => Period::Cycle, _ => Period::Month };
        if let Some(n) = arg("--net") { ui.net = n }
        if demo { ui.demo_speeds() }
        let mut animate = BOOL(1);
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut animate as *mut _ as _), Default::default());
        ui.load(false);
        let hidden = test.is_some();
        let mut st = State { ui, msgs, shared: Shared::new()?, target: None, scale, grow_from: 0, animate: animate.as_bool(), theme, demo, leaving: false, started: date::now(), test: test.map(|t| (t, 0)) };
        st.after(h);
        STATE.with(|s| *s.borrow_mut() = Some(st));
        SetTimer(Some(h), LIVE, 1000, None);
        SetTimer(Some(h), REFRESH, 120_000, None);
        if hidden { SetTimer(Some(h), TEST, 500, None); } else { let _ = ShowWindow(h, SW_SHOWNORMAL); }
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
        data::icon_pixels(HICON(i.0))
    }
}

fn main() {
    if let Err(e) = start() {
        unsafe { MessageBoxW(None, &HSTRING::from(format!("Data Usage couldn't start: {}", e.message())), w!("Data Usage"), MB_ICONERROR); }
    }
}
