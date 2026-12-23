//! The window on Linux. It talks to X11 directly, which also works on Wayland desktops through XWayland,
//! so one file runs on every distribution without installing anything.
#[path = "meter.rs"]
mod meter;

use crate::data::{Msg, Post, Worker, ICON};
use crate::gfx::{Gfx, Shared};
use crate::os;
use crate::settings::Settings;
use crate::ui::{self, Act, Ask, Page, Period, Ui};
use crate::{arg, date, update};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

type Fail = Box<dyn std::error::Error>;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        WM_PROTOCOLS, WM_DELETE_WINDOW, WM_CHANGE_STATE, UTF8_STRING, _NET_WM_NAME, _NET_WM_ICON, _NET_WM_PID, _NET_WM_STATE,
        _NET_WM_STATE_MAXIMIZED_VERT, _NET_WM_STATE_MAXIMIZED_HORZ, _NET_WM_MOVERESIZE, _NET_ACTIVE_WINDOW,
        _NET_WM_WINDOW_TYPE, _NET_WM_WINDOW_TYPE_NORMAL, _MOTIF_WM_HINTS,
    }
}

/// What the next picture has to cover, from small to large.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Draw { Nothing, Speed, Side, All }

struct State {
    c: RustConnection,
    root: Window,
    w: Window,
    gc: Gcontext,
    a: Atoms,
    keys: GetKeyboardMappingReply,
    first_key: u8,
    cursors: Vec<Cursor>,
    cursor: usize,
    size: (u32, u32),
    /// Pixels for each unit on this screen.
    dpi: f32,
    scale: f32,
    draw: Draw,
    gfx: Option<Gfx>,
    shared: Shared,
    ui: Ui,
    msgs: Receiver<Msg>,
    post: Post,
    theme: Option<bool>,
    system_dark: bool,
    animate: bool,
    grow_from: i64,
    pace: u32,
    pressed: Option<Instant>,
    mapped: bool,
    demo: bool,
    quit: bool,
}

fn system_dark() -> bool {
    if os::output("gsettings", &["get", "org.gnome.desktop.interface", "color-scheme"]).is_some_and(|s| s.contains("prefer-dark")) { return true }
    if os::output("gsettings", &["get", "org.gnome.desktop.interface", "gtk-theme"]).is_some_and(|s| s.to_lowercase().contains("dark")) { return true }
    std::fs::read_to_string(os::config().join("kdeglobals")).is_ok_and(|t| t.lines().any(|l| l.starts_with("ColorScheme=") && l.to_lowercase().contains("dark")))
}
fn animations() -> bool { os::output("gsettings", &["get", "org.gnome.desktop.interface", "enable-animations"]).as_deref() != Some("false") }
fn font() -> Option<String> { os::output("fc-match", &["-f", "%{family}", "sans-serif"]).map(|f| f.split(',').next().unwrap_or("").to_string()).filter(|f| !f.is_empty()) }

const LOGO: &[u8] = include_bytes!("../../assets/logo.png");
fn logo(n: u32) -> Option<std::sync::Arc<Vec<u8>>> { tiny_skia::Pixmap::decode_png(LOGO).ok().map(|p| os::shrink(&p, n)) }

// ---- start when signing in ----

fn autostart() -> PathBuf { os::config().join("autostart/data-usage-recorder.desktop") }
/// A path inside quotes, as desktop files want it.
fn quoted(p: &Path) -> String {
    let mut s = String::from("\"");
    for c in p.to_string_lossy().chars() { match c { '"' | '`' | '$' | '\\' => { s.push_str("\\\\"); s.push(c) } '%' => s.push_str("%%"), _ => s.push(c) } }
    s + "\""
}
fn set_autostart(on: bool) -> std::io::Result<()> {
    let f = autostart();
    if !on { return match std::fs::remove_file(f) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e), _ => Ok(()) } }
    std::fs::create_dir_all(f.parent().unwrap())?;
    std::fs::write(f, format!("[Desktop Entry]\nType=Application\nName=Data Usage recorder\nComment=Counts data use for the Data Usage app\nExec={} --record\nIcon=data-usage\nNoDisplay=true\n", quoted(&std::env::current_exe()?)))
}

/// Asks where to save the current view. Without a file dialog it goes to the home folder.
fn export(name: &str, text: &str) -> String {
    let home = std::env::var("HOME").unwrap_or("/tmp".into());
    let dir = os::output("xdg-user-dir", &["DOWNLOAD"]).filter(|d| Path::new(d).is_dir()).unwrap_or(home);
    let start = format!("{dir}/{name}");
    let ask = |cmd: &str, args: &[&str]| Command::new(cmd).args(args).stderr(std::process::Stdio::null()).output().ok().map(|o| o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string()));
    let pick = ask("zenity", &["--file-selection", "--save", "--confirm-overwrite", "--title=Save as", &format!("--filename={start}")]).or_else(|| ask("kdialog", &["--getsavefilename", &start, "text/csv"]));
    let p = match pick { Some(None) => return String::new(), Some(Some(p)) if !p.is_empty() => p, _ => start };
    match std::fs::write(&p, text) { Ok(()) => format!("Saved to {p}"), Err(e) => format!("Couldn't save: {e}") }
}

impl State {
    fn need(&mut self, d: Draw) { if d > self.draw { self.draw = d } }

    fn message(&self, kind: Atom, data: [u32; 5]) {
        let e = ClientMessageEvent::new(32, self.w, kind, data);
        let _ = self.c.send_event(false, self.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, e);
        let _ = self.c.flush();
    }

    fn show(&mut self) {
        let _ = self.c.map_window(self.w);
        self.message(self.a._NET_ACTIVE_WINDOW, [2, 0, 0, 0, 0]);
        self.need(Draw::All);
    }

    fn paint(&mut self) -> Result<(), Fail> {
        let mut what = std::mem::replace(&mut self.draw, Draw::Nothing);
        if what == Draw::Nothing || !self.mapped { return Ok(()) }
        let (w, h) = self.size;
        if w < 64 || h < 64 { return Ok(()) }
        // Too small a window for the layout? Then draw it a little smaller instead of cutting it off.
        self.scale = self.dpi.min(w as f32 / 1020.0).min(h as f32 / 600.0);
        if self.gfx.as_ref().is_none_or(|g| g.size() != (w, h)) { what = Draw::All; self.gfx = Gfx::new(w, h, self.scale); }
        if self.ui.focus.is_some() && what == Draw::Side { what = Draw::All }
        let Some(g) = &self.gfx else { return Ok(()) };
        let mut wide = w;
        match what {
            Draw::All => self.ui.draw(&self.shared, g, w as f32 / self.scale, h as f32 / self.scale),
            Draw::Side => { self.ui.draw_side_only(&self.shared, g, h as f32 / self.scale); wide = ((ui::SIDE + 1.0) * self.scale).ceil() as u32 }
            _ => self.ui.draw_speed(&self.shared, g),
        }
        // Rows are sent in pieces no larger than the screen server accepts.
        let wide = wide.min(w) as usize;
        let rows = ((self.c.maximum_request_bytes() - 64) / (wide * 4)).clamp(1, h as usize);
        let px = g.pixels();
        let mut part = Vec::new();
        for y in (0..h as usize).step_by(rows) {
            let n = rows.min(h as usize - y);
            let all = &px[y * w as usize * 4..(y + n) * w as usize * 4];
            let data = if wide == w as usize { all } else {
                part.clear();
                for r in all.chunks_exact(w as usize * 4) { part.extend_from_slice(&r[..wide * 4]) }
                &part
            };
            self.c.put_image(ImageFormat::Z_PIXMAP, self.w, self.gc, wide as u16, n as u16, 0, y as i16, 0, 24, data)?;
        }
        self.c.flush()?;
        if what >= Draw::Side { self.pace = if self.ui.grow > 0.0 && self.ui.grow < 1.0 { 16 } else { self.ui.motion.borrow().pace() } }
        Ok(())
    }

    /// Starts the graph animation if a new view was asked for.
    fn after(&mut self) {
        if self.ui.grow == 0.0 && self.ui.ready() {
            if self.animate { self.grow_from = date::now(); self.ui.grow = 0.001 } else { self.ui.grow = 1.0 }
        }
        self.need(Draw::All);
    }

    fn notes(&mut self) {
        if self.demo { return }
        let list = self.ui.alerts();
        if !list.is_empty() { os::notify("Data limit", &list.join("\n")) }
        if let Some(n) = self.ui.update_due() { os::notify("Data Usage update", &n) }
        if let Some(n) = self.ui.left_note() { os::notify("Data Usage is ready", &n) }
        if let Some(n) = self.ui.weekly_note() { os::notify("Weekly summary", &n) }
    }

    fn check_update(&self) { let post = self.post.clone(); std::thread::spawn(move || update::check(|n| post.send(Msg::Update(n)))); }

    fn ask(&mut self, a: Ask) {
        match a {
            Ask::Nothing | Ask::Block(..) | Ask::WinSettings => {}
            Ask::Changed => { self.system_dark = system_dark(); self.recolor() }
            Ask::Leave => { self.ui.left = true; self.hide() }
            Ask::CheckUpdate => self.check_update(),
            Ask::Restart => { let post = self.post.clone(); std::thread::spawn(move || post.send(Msg::Update(update::install()))); }
            Ask::GetUpdate => { let _ = os::launch(Command::new("xdg-open").arg(update::PAGE)); }
            Ask::Folder => { let _ = os::launch(Command::new("xdg-open").arg(os::folder())); }
            Ask::Startup => {
                let on = !self.ui.startup;
                if self.demo { self.ui.startup = on; return }
                self.ui.help = set_autostart(on).err().map_or(String::new(), |e| format!("Couldn't change this: {e}"));
                self.ui.startup = autostart().exists();
            }
            Ask::Export => {
                let ((name, text), post) = (self.ui.csv(), self.post.clone());
                std::thread::spawn(move || { let said = export(&name, &text); if !said.is_empty() { post.send(Msg::Status(said)) } });
            }
            Ask::Min => self.message(self.a.WM_CHANGE_STATE, [3, 0, 0, 0, 0]),
            Ask::Max => self.message(self.a._NET_WM_STATE, [2, self.a._NET_WM_STATE_MAXIMIZED_VERT, self.a._NET_WM_STATE_MAXIMIZED_HORZ, 1, 0]),
            Ask::Close => self.quit = true,
        }
    }

    fn hide(&mut self) { let _ = self.c.unmap_window(self.w); let _ = self.c.flush(); }
    fn recolor(&mut self) { self.ui.dark = self.theme.or(self.ui.settings.theme()).unwrap_or(self.system_dark); self.need(Draw::All) }

    /// Which edge of the window is under the pointer, in the order X11 window managers count them.
    fn edge(&self, x: i32, y: i32) -> Option<u32> {
        if self.ui.maximized { return None }
        let (e, w, h) = ((6.0 * self.dpi) as i32, self.size.0 as i32, self.size.1 as i32);
        match (x < e, y < e, x >= w - e, y >= h - e) {
            (true, true, ..) => Some(0), (_, true, true, _) => Some(2), (_, _, true, true) => Some(4), (true, _, _, true) => Some(6),
            (_, true, ..) => Some(1), (_, _, true, _) => Some(3), (.., true) => Some(5), (true, ..) => Some(7), _ => None,
        }
    }

    fn point_at(&mut self, k: usize) {
        if k == self.cursor { return }
        self.cursor = k;
        let _ = self.c.change_window_attributes(self.w, &ChangeWindowAttributesAux::new().cursor(self.cursors[k]));
    }

    fn key(&mut self, code: u8, state: u16) {
        let per = self.keys.keysyms_per_keycode as usize;
        let at = (code.saturating_sub(self.first_key)) as usize * per;
        let get = |i: usize| self.keys.keysyms.get(at + i).copied().filter(|_| i < per).unwrap_or(0);
        let (shift, caps, ctrl) = (state & 1 != 0, state & 2 != 0, state & 4 != 0);
        // The second layout of the keyboard sits behind the first.
        let group = if state >> 13 & 3 != 0 && get(2) != 0 { 2 } else { 0 };
        let mut sym = get(group + shift as usize);
        if sym == 0 { sym = get(group) }
        let numpad = |s: u32| if (0xffb0..=0xffb9).contains(&s) { s - 0xffb0 + 0x30 } else if s == 0xffae || s == 0xffac { 0x2e } else { s };
        if state & 16 != 0 && (0xff95..=0xff9f).contains(&sym) { sym = get(group + 1) }
        match sym {
            0xff09 | 0xfe20 => self.ui.tab(shift),
            0xff0d | 0xff8d => { let a = self.ui.enter(); self.ask(a) }
            0xffc2 => self.ui.load(true),
            0x66 | 0x46 if ctrl => if self.ui.page == Page::Overview { self.ui.run(Act::Field(ui::SEARCH)); },
            0xff1b => { self.ui.run(if self.ui.limit_is_open() { Act::Limit } else if self.ui.page == Page::Overview { Act::ClearSearch } else { Act::Page(Page::Overview) }); }
            0xff54 => self.ui.scroll(2, 40.0),
            0xff52 => self.ui.scroll(2, -40.0),
            0xff56 => self.ui.scroll(1, 300.0),
            0xff55 => self.ui.scroll(1, -300.0),
            0xff08 => self.ui.typed('\u{8}'),
            _ if ctrl => return,
            s => {
                let c = match numpad(s) { c @ (0x20..=0x7e | 0xa0..=0xff) => char::from_u32(c), c if c >> 24 == 1 => char::from_u32(c & 0xffffff), _ => None };
                let Some(c) = c else { return };
                self.ui.typed(if caps && !shift { c.to_uppercase().next().unwrap_or(c) } else { c });
            }
        }
        self.after();
    }

    fn event(&mut self, e: Event) -> Result<(), Fail> {
        match e {
            Event::Expose(e) => if e.count == 0 { self.need(Draw::All) },
            Event::ConfigureNotify(e) => { let s = (e.width as u32, e.height as u32); if s != self.size { self.size = s; self.need(Draw::All) } }
            Event::MapNotify(_) => { self.mapped = true; self.ui.left = false; if self.ui.settings.refresh() > 0 { self.ui.auto() } self.need(Draw::All) }
            Event::UnmapNotify(_) => { self.mapped = false; self.gfx = None; self.pace = 0 }
            Event::DestroyNotify(_) => { self.mapped = false; self.quit = true }
            Event::ClientMessage(e) => if e.data.as_data32()[0] == self.a.WM_DELETE_WINDOW { self.quit = true },
            Event::PropertyNotify(e) if e.atom == self.a._NET_WM_STATE => {
                // The window can be gone before the answer comes.
                let Ok(r) = self.c.get_property(false, self.w, e.atom, AtomEnum::ATOM, 0, 32)?.reply() else { return Ok(()) };
                self.ui.maximized = r.value32().is_some_and(|mut v| v.any(|x| x == self.a._NET_WM_STATE_MAXIMIZED_VERT));
                self.need(Draw::All);
            }
            Event::MappingNotify(_) => { let s = self.c.setup(); self.keys = self.c.get_keyboard_mapping(s.min_keycode, s.max_keycode - s.min_keycode + 1)?.reply()? }
            Event::FocusIn(_) => { self.ui.active = true; self.need(Draw::All) }
            Event::FocusOut(_) => { self.ui.active = false; self.need(Draw::All) }
            Event::MotionNotify(e) => {
                let p = (e.event_x as f32 / self.scale, e.event_y as f32 / self.scale);
                let old = self.ui.mouse;
                self.ui.mouse = p;
                if self.ui.dragging(p.1) || self.ui.hit(old) != self.ui.hit(p) || self.ui.cell(p) != self.ui.cell(old) { self.need(Draw::All) }
                let edge = self.edge(e.event_x as i32, e.event_y as i32);
                self.point_at(match edge { Some(k) => 2 + k as usize, None => self.ui.hit(p).is_some() as usize });
            }
            Event::LeaveNotify(_) => { self.ui.mouse = (-1.0, -1.0); self.need(Draw::All) }
            Event::ButtonPress(e) => {
                let p = (e.event_x as f32 / self.scale, e.event_y as f32 / self.scale);
                match e.detail {
                    4 => { self.ui.wheel(-60.0); self.need(Draw::All) }
                    5 => { self.ui.wheel(60.0); self.need(Draw::All) }
                    1 => {
                        let edge = self.edge(e.event_x as i32, e.event_y as i32);
                        let title = p.1 < ui::CAPTION && self.ui.hit(p).is_none();
                        if edge.is_some() || title {
                            let twice = title && self.pressed.replace(Instant::now()).is_some_and(|t| t.elapsed() < Duration::from_millis(400));
                            if twice { self.pressed = None; self.ask(Ask::Max) } else {
                                self.c.ungrab_pointer(e.time)?;
                                self.message(self.a._NET_WM_MOVERESIZE, [e.root_x as i32 as u32, e.root_y as i32 as u32, edge.unwrap_or(8), 1, 1]);
                            }
                            return Ok(());
                        }
                        if !self.ui.press(p) { let a = self.ui.click(p); self.ask(a) }
                        self.after();
                    }
                    _ => {}
                }
            }
            Event::ButtonRelease(e) => if e.detail == 1 { self.ui.release(); self.need(Draw::All) },
            Event::KeyPress(e) => self.key(e.detail, u16::from(e.state)),
            _ => {}
        }
        Ok(())
    }

    /// Runs until the window is closed.
    fn run(&mut self, bell: i32, door: Option<std::os::unix::net::UnixListener>) -> Result<(), Fail> {
        let (mut second, mut minute, mut refresh) = (Instant::now(), Instant::now(), Instant::now());
        let mut minutes = 0u32;
        while !self.quit {
            while let Some(e) = self.c.poll_for_event()? { self.event(e)? }
            self.paint()?;
            if self.quit { break }
            // Sleep until something happens, the next picture is due, or a second has passed.
            let frame = if self.pace > 0 && self.mapped { self.pace } else { 1000 };
            let left = Duration::from_secs(1).saturating_sub(second.elapsed()).as_millis().min(frame as u128) as i32;
            let read = libc::POLLIN;
            let mut p = [libc::pollfd { fd: self.c.stream().as_raw_fd(), events: read, revents: 0 }, libc::pollfd { fd: bell, events: read, revents: 0 }, libc::pollfd { fd: door.as_ref().map_or(-1, |d| d.as_raw_fd()), events: read, revents: 0 }];
            let n = unsafe { libc::poll(p.as_mut_ptr(), 3, left.max(1)) };
            if p[1].revents & read != 0 {
                let mut v = 0u64;
                unsafe { libc::read(bell, &mut v as *mut u64 as _, 8); }
                while let Ok(x) = self.msgs.try_recv() { self.ui.receive(x) }
                if self.ui.export_due() { self.ask(Ask::Export) }
                if self.ui.restart { return Ok(()) }
                self.notes();
                self.after();
            }
            if let (true, Some(d)) = (p[2].revents & read != 0, &door) {
                // Opened a second time ("w"), or the recorder asks whether a window is there ("?").
                if let Ok((mut s, _)) = d.accept() {
                    use std::io::{Read, Write};
                    let mut b = [0u8];
                    let _ = s.set_read_timeout(Some(Duration::from_millis(300)));
                    if os::trusted(&s) && s.read_exact(&mut b).is_ok() { let _ = s.write_all(&b); if b[0] == b'w' { self.show() } }
                }
            }
            if n == 0 && self.pace > 0 && self.mapped {
                let growing = self.ui.grow > 0.0 && self.ui.grow < 1.0;
                if growing { self.ui.grow = ((date::now() - self.grow_from) as f32 / 10_000.0 / ui::GROW_MS).clamp(0.001, 1.0) }
                let side = !growing && self.ui.motion.borrow().side_only(date::now());
                self.need(if side { Draw::Side } else { Draw::All });
            }
            if second.elapsed() >= Duration::from_secs(1) {
                second = Instant::now();
                if self.ui.second() { self.need(Draw::All) }
                if !self.demo {
                    let c = self.ui.snap.adapter.as_deref().and_then(os::counters);
                    if let Some(n) = self.ui.tick(c) { os::notify("Hotspot", &n) }
                }
                self.need(Draw::Speed);
            }
            let every = self.ui.settings.refresh() as u64;
            if every > 0 && refresh.elapsed() >= Duration::from_secs(every) { refresh = Instant::now(); if self.mapped { self.ui.auto() } }
            if minute.elapsed() >= Duration::from_secs(60) {
                minute = Instant::now();
                minutes += 1;
                let dark = system_dark();
                if dark != self.system_dark { self.system_dark = dark; self.recolor() }
                if minutes % 1440 == 0 && !self.demo && self.ui.settings.on("updates", true) { self.check_update() }
                if (!self.mapped || every == 0) && minutes % 5 == 0 { self.ui.check_totals() }
            }
        }
        Ok(())
    }
}

/// `--test <folder>`: saves pictures and the numbers read, without opening a window.
fn test(mut ui: Ui, msgs: Receiver<Msg>, dir: &Path) -> Result<(), Fail> {
    let start = Instant::now();
    let shared = Shared::new(font());
    let wait = |ui: &mut Ui, done: &dyn Fn(&Ui) -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(ui) && Instant::now() < end { if let Ok(m) = msgs.recv_timeout(Duration::from_millis(200)) { ui.receive(m) } }
    };
    let picture = |ui: &mut Ui, name: &str| -> Result<(), Fail> {
        ui.grow = 1.0;
        let g = Gfx::new(1220, 800, 1.0).ok_or("no picture")?;
        ui.draw(&shared, &g, 1220.0, 800.0);
        Ok(g.save(&dir.join(name))?)
    };
    wait(&mut ui, &|u| u.loaded);
    std::fs::write(dir.join("time.txt"), format!("{:.1} s to load", start.elapsed().as_secs_f32()))?;
    let mut t = String::new();
    for a in &ui.apps { t += &format!("app\t{}\t{}\n", a.name, a.use_.0 + a.use_.1) }
    for n in &ui.snap.nets { t += &format!("net\t{}\t{}\n", n.0, n.1.values().map(|b| b.0 + b.1).sum::<u64>()) }
    std::fs::write(dir.join("dump.txt"), t)?;
    picture(&mut ui, "main.png")?;
    if let Some(n) = ui.apps.get(1).or(ui.apps.first()).map(|a| a.name.clone()) {
        ui.run(Act::App(n));
        wait(&mut ui, &Ui::detail_ready);
        ui.mouse = (560.0, 420.0);
        picture(&mut ui, "detail.png")?;
        ui.mouse = (-1.0, -1.0);
    }
    ui.run(Act::Page(Page::Insights));
    wait(&mut ui, &Ui::insights_ready);
    picture(&mut ui, "insights.png")?;
    ui.run(Act::Page(Page::Settings));
    picture(&mut ui, "settings.png")
}

fn start() -> Result<(), Fail> {
    let has = |f: &str| std::env::args().any(|a| a == f);
    let (demo, shots) = (has("--demo"), arg("--test").map(PathBuf::from));
    let door = if demo || shots.is_some() { None } else {
        match os::listen("window") { Ok(d) => Some(d), Err(_) => { let _ = os::tell("window", b'w'); return Ok(()) } }
    };
    let dir = os::folder();
    std::fs::create_dir_all(&dir)?;
    // Demo runs never touch the saved settings.
    let mut settings = Settings::load((!demo).then(|| dir.join("settings.txt")));
    if demo { let _ = settings.set("limit:", Some("120".into())); }
    let theme = arg("--theme").map(|t| t == "dark");
    let system = system_dark();
    let dark = theme.or(settings.theme()).unwrap_or(system);
    let bell = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    let ((out, msgs), (cmds, inbox)) = (channel(), channel());
    let latest = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let post = Post { out, window: bell as usize };
    let (seen, known, to, slow) = (latest.clone(), settings.networks(), post.clone(), demo && has("--slow"));
    std::thread::spawn(move || {
        let mut w = Worker::new(to, seen, demo, Some(dir.join("history.txt")), known);
        w.slow = slow;
        w.run(inbox)
    });
    let mut ui = Ui::new(settings, dark, cmds, latest);
    ui.logo = logo(ICON);
    ui.startup = !demo && autostart().exists();
    ui.period = match arg("--period").as_deref() { Some("today") => Period::Today, Some("7") => Period::Week, Some("cycle") => Period::Cycle, Some("last") => Period::Last, Some("all") => Period::All, _ => Period::Month };
    if let Some(n) = arg("--net") { ui.net = n }
    if demo { ui.demo_speeds() }
    let animate = shots.is_none() && animations();
    ui.motion.borrow_mut().on = animate;
    ui.load(false);
    if let Some(d) = shots { return test(ui, msgs, &d) }
    if !demo && ui.settings.on("updates", true) { let post = post.clone(); std::thread::spawn(move || update::check(|n| if n != update::News::Unreachable { post.send(Msg::Update(n)) })); }

    let (c, n) = x11rb::connect(None).map_err(|e| format!("No screen found ({e}). Data Usage needs a desktop with X11 or XWayland."))?;
    let screen = c.setup().roots[n].clone();
    if screen.root_depth != 24 { return Err("This screen doesn't show 24-bit colors.".into()) }
    let db = x11rb::resource_manager::new_from_default(&c)?;
    let dpi = db.get_value::<f32>("Xft.dpi", "").ok().flatten().map_or(1.0, |d| d / 96.0).clamp(1.0, 4.0);
    let a = Atoms::new(&c)?.reply()?;
    let (sw, sh) = (screen.width_in_pixels as u32, screen.height_in_pixels as u32);
    let (w, h) = (((1220.0 * dpi) as u32).min(sw), ((800.0 * dpi) as u32).min(sh));
    let (win, gc) = (c.generate_id()?, c.generate_id()?);
    let mask = EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY | EventMask::PROPERTY_CHANGE | EventMask::FOCUS_CHANGE | EventMask::POINTER_MOTION | EventMask::LEAVE_WINDOW | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::KEY_PRESS;
    c.create_window(24, win, screen.root, ((sw - w) / 2) as i16, ((sh - h) / 2) as i16, w as u16, h as u16, 0, WindowClass::INPUT_OUTPUT, screen.root_visual, &CreateWindowAux::new().event_mask(mask).background_pixmap(x11rb::NONE))?;
    c.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
    let set = PropMode::REPLACE;
    c.change_property8(set, win, AtomEnum::WM_NAME, AtomEnum::STRING, b"Data Usage")?;
    c.change_property8(set, win, a._NET_WM_NAME, a.UTF8_STRING, b"Data Usage")?;
    c.change_property8(set, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"data-usage\0data-usage\0")?;
    c.change_property32(set, win, a.WM_PROTOCOLS, AtomEnum::ATOM, &[a.WM_DELETE_WINDOW])?;
    c.change_property32(set, win, a._NET_WM_PID, AtomEnum::CARDINAL, &[std::process::id()])?;
    c.change_property32(set, win, a._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, &[a._NET_WM_WINDOW_TYPE_NORMAL])?;
    c.change_property32(set, win, a._MOTIF_WM_HINTS, a._MOTIF_WM_HINTS, &[2, 0, 0, 0, 0])?; // the app draws its own title bar
    // Smallest size, and "please center" by giving a position.
    let mut hints = [0u32; 18];
    (hints[0], hints[5], hints[6]) = (1 << 2 | 1 << 4, (760.0 * dpi) as u32, (450.0 * dpi) as u32);
    c.change_property32(set, win, AtomEnum::WM_NORMAL_HINTS, AtomEnum::WM_SIZE_HINTS, &hints)?;
    if let Some(l) = logo(64) {
        let icon: Vec<u32> = [64, 64].into_iter().chain(l.chunks_exact(4).map(|p| u32::from_le_bytes(p.try_into().unwrap()))).collect();
        c.change_property32(set, win, a._NET_WM_ICON, AtomEnum::CARDINAL, &icon)?;
    }
    let cursors = {
        let k = x11rb::cursor::Handle::new(&c, n, &db)?.reply()?;
        ["left_ptr", "hand2", "top_left_corner", "top_side", "top_right_corner", "right_side", "bottom_right_corner", "bottom_side", "bottom_left_corner", "left_side"].iter().map(|x| k.load_cursor(&c, x)).collect::<Result<Vec<_>, _>>()?
    };
    let s = c.setup();
    let (first_key, count) = (s.min_keycode, s.max_keycode - s.min_keycode + 1);
    let keys = c.get_keyboard_mapping(first_key, count)?.reply()?;
    c.map_window(win)?;
    c.flush()?;
    let mut st = State { root: screen.root, w: win, gc, a, keys, first_key, cursors, cursor: usize::MAX, size: (w, h), dpi, scale: dpi, draw: Draw::All, gfx: None, shared: Shared::new(font()), ui, msgs, post, theme, system_dark: system, animate, grow_from: 0, pace: 0, pressed: None, mapped: false, demo, quit: false, c };
    st.point_at(0);
    st.after();
    let r = st.run(bell, door);
    if st.ui.restart {
        // The window goes first, so the new one doesn't take it for a second copy.
        drop(st);
        return Ok(update::restart()?);
    }
    if !demo && !st.ui.settings.on("tray", true) { let _ = os::tell("recorder", b'q'); }
    r
}

pub fn main() {
    if std::env::args().any(|a| a == "--record") { return meter::run() }
    if std::env::args().any(|a| a == "--version") { return println!("Data Usage {}", update::MINE) }
    if let Err(e) = start() {
        eprintln!("Data Usage couldn't start: {e}");
        os::notify("Data Usage couldn't start", &e.to_string());
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_quoted() { assert_eq!(quoted(Path::new("/a b/$x%")), "\"/a b/\\\\$x%%\"") }

    #[test]
    fn the_logo_can_be_read() { assert_eq!(logo(48).unwrap().len(), 48 * 48 * 4) }
}
