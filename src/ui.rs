//! What the window shows and how it reacts. Everything is laid out again on each draw.
mod pages;
use crate::data::{total, App, Bytes, Cmd, Days, Insights, Msg, Snapshot};
use crate::date;
use crate::firewall::{blockable, Blocked};
use crate::update::{self, News};
use crate::gfx::{bold, rect, symbol, text, title, Align, Font, Gfx, Rect, Shared};
use crate::motion::{fade, mix, Motion};
use crate::settings::Settings;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

const LINUX: bool = cfg!(target_os = "linux");
const GB: f64 = 1073741824.0;
const MB: f64 = 1048576.0;
/// `typing` value for the app search box; 0 and 1 are the limit form.
pub const SEARCH: usize = 2;
pub const SIDE: f32 = 248.0;
pub const CAPTION: f32 = 36.0;
pub const GROW_MS: f32 = 350.0;

pub struct Theme { page: u32, side: u32, card: u32, ink: u32, ink2: u32, grid: u32, base: u32, line: u32, hover: u32, sel: u32, down: u32, up: u32 }
const ACCENT: u32 = 0xff2370cd;
const GOOD: u32 = 0xff0aac23;
const WARN: u32 = 0xfffbb315;
const BAD: u32 = 0xffdc3c3d;
const WHITE: u32 = 0xffffffff;
const LIGHT: Theme = Theme { page: 0xfff4f5f8, side: 0xffffffff, card: 0xffffffff, ink: 0xff16181d, ink2: 0xff5f6672, grid: 0xffe8eaee, base: 0xffc3c8d0, line: 0x160b0f1a, hover: 0xffeff1f5, sel: 0xffe6eefa, down: 0xff257de0, up: 0xfff47230 };
const DARK: Theme = Theme { page: 0xff0e0f12, side: 0xff131519, card: 0xff17191e, ink: 0xfff1f2f4, ink2: 0xff9a9fa8, grid: 0xff282b32, base: 0xff444953, line: 0x14ffffff, hover: 0xff20232a, sel: 0xff232a36, down: 0xff338ced, up: 0xffe76624 };

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Period { Today, Week, Month, Cycle, Last, All }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page { Overview, Insights, Settings }

#[derive(Clone, PartialEq, Debug)]
pub enum Act { Period(Period), Net(String), Table, Limit, Field(usize), Save, App(String), Refresh, WinSettings, Page(Page), Week(i64), StartDay(i32), Hotspot(&'static str), Folder, Set(&'static str, &'static str), Startup, Toggle(&'static str, bool), Export, ClearSearch, Leave, Block(String, bool), Unblock(String), CheckUpdate, GetUpdate, Restart, Min, Max, Close }

/// Things only the window itself can do.
pub enum Ask { Nothing, WinSettings, Changed, Startup, Export, Leave, Folder, Block(bool, Vec<String>), CheckUpdate, GetUpdate, Restart, Min, Max, Close }

/// How far a new version is: only `Ready` and `ByHand` need a person.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stage { Loading, Ready, ByHand, Installing }

/// A refresh someone is waiting for. `ended` is when it finished, 0 before that.
struct Job { done: u32, total: u32, ok: bool, since: i64, ended: i64 }

struct Zone { r: Rect, act: Act }
#[derive(Default, Clone, Copy)]
struct Panel { r: Rect, content: f32, scroll: f32 }

pub struct Ui {
    pub settings: Settings,
    pub dark: bool,
    pub maximized: bool,
    pub period: Period,
    pub net: String,
    pub snap: Snapshot,
    pub apps: Vec<App>,
    pub loaded: bool,
    pub grow: f32,
    pub logo: Option<Arc<Vec<u8>>>,
    pub fields: [String; 2],
    pub help: String,
    /// The control picked with the keyboard: remembered by what it does, as its place can change.
    pub focus: Option<Act>,
    pub blocked: Option<Blocked>,
    /// What happened to the last block or unblock.
    block_note: String,
    update: Option<(String, Stage)>,
    /// A new version is in place: close, and open that one.
    pub restart: bool,
    pub update_note: String,
    export_waits: bool,
    pub motion: RefCell<Motion>,
    job: Option<Job>,
    older: Option<(u32, u32)>,
    /// The window was left on purpose; say when reading is finished.
    pub left: bool,
    asked: i64,
    pub startup: bool,
    /// Whether Ctrl+Alt+N could be claimed; another app may already have it.
    pub hotkey: bool,
    pub search: String,
    pub page: Page,
    week: i64,
    insights: Option<Insights>,
    session: Option<pages::Session>,
    loading: bool,
    status: String,
    table: bool,
    limit_open: bool,
    typing: Option<usize>,
    /// When the text cursor was last used: it stays on while typing and blinks afterwards.
    caret: i64,
    /// Milliseconds the text cursor is on and off, as set in Windows; `u32::MAX` means it never blinks.
    pub blink: u32,
    /// Does the keyboard belong to this window?
    pub active: bool,
    open: Option<String>,
    detail: Option<(String, String, Option<Vec<(i64, u64)>>)>,
    speeds: VecDeque<(f64, f64)>,
    counters: Option<(u64, u64, i64)>,
    pub mouse: (f32, f32),
    zones: Vec<Zone>,
    panels: [Panel; 3], // networks, main column, apps
    chart: Rect,
    /// The whole graph or heatmap, with its columns and rows.
    grid: (Rect, usize, usize),
    live: (Rect, Rect), // speed card and the area it may draw in
    drag: Option<(usize, f32, f32)>,
    cmds: Sender<Cmd>,
    latest: Arc<AtomicU32>,
}

pub fn size(b: f64) -> String {
    if b >= 100.0 * GB { format!("{:.0} GB", b / GB) }
    else if b >= GB { format!("{:.1} GB", b / GB) }
    else if b >= MB { format!("{:.0} MB", b / MB) }
    else { format!("{:.0} KB", (b / 1024.0).ceil()) }
}
fn sz(b: u64) -> String { size(b as f64) }
fn speed(b: f64) -> String { if b >= MB { format!("{:.1} MB/s", b / MB) } else { format!("{:.0} KB/s", b / 1024.0) } }
fn short_num(v: f64) -> String { let s = format!("{v:.2}"); s.trim_end_matches('0').trim_end_matches('.').to_string() }

fn nice_max(v: f64) -> f64 {
    if v <= 0.0 { return MB }
    let unit = if v >= GB { GB } else { MB };
    let x = v / unit;
    let p = 10f64.powf(x.log10().floor());
    [1.0, 2.0, 4.0, 5.0, 10.0].iter().find(|m| x <= **m * p).unwrap_or(&10.0) * p * unit
}

/// One CSV value. A leading = + - @ would run as a formula, and anyone nearby can name a Wi-Fi network.
fn cell(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@']) { format!("'{s}") } else { s.to_string() };
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
}

fn sum(days: &Days, from: i64, to: i64) -> Bytes { days.range(from..=to.max(from)).fold((0, 0), |a, (_, b)| (a.0 + b.0, a.1 + b.1)) }

struct Bucket { key: String, label: String, tip: String, b: Bytes }

impl Ui {
    pub fn new(settings: Settings, dark: bool, cmds: Sender<Cmd>, latest: Arc<AtomicU32>) -> Self {
        Self {
            settings, dark, maximized: false, period: Period::Month, net: String::new(), snap: Default::default(), apps: vec![], loaded: false, grow: 1.0, logo: None,
            fields: Default::default(), help: String::new(), focus: None, blocked: None, block_note: String::new(), update: None, restart: false, update_note: String::new(), export_waits: false, motion: Default::default(), job: None, older: None, left: false, asked: date::now(), startup: false, hotkey: true, search: String::new(), page: Page::Overview, week: date::monday(date::today()) - 7, insights: None, session: None, loading: false, status: "Reading from Windows...".into(), table: false, limit_open: false, typing: None, caret: 0, blink: 530, active: false,
            open: None, detail: None, speeds: Default::default(), counters: None, mouse: (-1.0, -1.0), zones: vec![], panels: Default::default(), chart: Rect::default(), grid: Default::default(), live: Default::default(), drag: None, cmds, latest,
        }
    }

    fn theme(&self) -> &'static Theme { if self.dark { &DARK } else { &LIGHT } }

    fn cycle_start(&self) -> i64 {
        let t = date::today();
        let (y, m, _) = date::civil(t);
        let s = date::from_civil(y, m, self.settings.cycle_day());
        if s > t { date::add_month(s, -1) } else { s }
    }

    /// First and last day of the chosen period.
    fn range(&self) -> (i64, i64) {
        let t = date::today();
        let c = self.cycle_start();
        match self.period {
            Period::Today => (t, t),
            Period::Week => (t - 6, t),
            Period::Month => (t - 29, t),
            Period::Cycle => (c, t),
            Period::Last => (date::add_month(c, -1), c - 1),
            Period::All => (self.since().min(t), t),
        }
    }

    /// The first day in the saved history.
    fn since(&self) -> i64 { self.snap.nets.iter().filter_map(|n| n.1.keys().next()).min().copied().unwrap_or(i64::MAX) }
    fn nets_sum(&self, net: &str, from: i64, to: i64) -> Bytes { self.sum(net, from, to) }

    fn sum(&self, net: &str, from: i64, to: i64) -> Bytes {
        self.snap.nets.iter().filter(|n| net.is_empty() || n.0 == net).fold((0, 0), |a, n| { let b = sum(&n.1, from, to); (a.0 + b.0, a.1 + b.1) })
    }

    pub fn load(&mut self, refresh: bool) { self.request(refresh, false) }

    /// Automatic refresh: skipped while an earlier read is still going, so they never pile up.
    pub fn auto(&mut self) { if !self.loading { self.request(true, true) } }
    pub fn away(&self, gone: bool) { let _ = self.cmds.send(Cmd::Away(gone)); }
    pub fn check_totals(&self) { let _ = self.cmds.send(Cmd::Totals); }
    pub fn say(&mut self, s: String) { self.status = s }

    fn request(&mut self, refresh: bool, quiet: bool) {
        self.loading = true;
        let id = self.latest.fetch_add(1, Ordering::Relaxed) + 1;
        if refresh && !quiet { self.job = Some(Job { done: 0, total: 0, ok: true, since: date::now(), ended: 0 }) }
        if !refresh { self.asked = date::now(); self.grow = 0.0; self.loaded = false; self.apps.clear() }
        let (mut from, to) = self.range();
        if self.period == Period::All { from = 0 } // the reader knows how far back it goes
        let _ = self.cmds.send(Cmd::Load { id, from, to, net: self.net.clone(), refresh, quiet });
    }

    fn ask_detail(&mut self) {
        if let Some(a) = self.apps.iter().find(|a| Some(&a.name) == self.open.as_ref()) {
            let _ = self.cmds.send(Cmd::Detail { app: a.name.clone(), ids: a.ids.clone(), net: self.net.clone() });
        }
    }

    pub fn receive(&mut self, m: Msg) {
        match m {
            Msg::Status(s) => self.status = s,
            Msg::Snapshot(s) => {
                if s.adapter != self.snap.adapter { self.counters = None }
                self.snap = s;
                if !self.net.is_empty() && !self.snap.nets.iter().any(|n| n.0 == self.net) { self.net.clear(); self.load(false) }
            }
            Msg::Apps(id, a) => if id == self.latest.load(Ordering::Relaxed) { self.apps = a; self.loaded = true; self.ask_detail(); self.ask_insights() },
            Msg::Insights(i) => self.insights = Some(i),
            Msg::Idle(id, ok) => if id == self.latest.load(Ordering::Relaxed) {
                self.loading = false;
                if let Some(j) = self.job.as_mut().filter(|j| j.ended == 0) { j.ended = date::now(); j.ok = ok }
            },
            Msg::Progress(done, total) => {
                let j = self.job.get_or_insert(Job { done, total, ok: true, since: date::now(), ended: 0 });
                (j.done, j.total, j.ended) = (done, total, 0);
            }
            Msg::Older(done, total) => self.older = (total > 0).then_some((done, total)),
            Msg::Detail(app, net, d) => self.detail = Some((app, net, d)),
            Msg::Blocked(b, note) => { if b.is_some() { self.blocked = b } self.block_note = note }
            Msg::Update(n) => match n {
                News::Unreachable => self.update_note = "Couldn't reach GitHub. Check your connection and try again.".into(),
                News::Latest => { self.update_note = "You have the latest version.".into(); self.update = None }
                News::Loading(v) => { self.update_note = format!("Downloading version {v}..."); self.update = Some((v, Stage::Loading)) }
                News::Ready(v) => { self.update_note = format!("Version {v} is downloaded and ready."); self.update = Some((v, Stage::Ready)) }
                News::ByHand(v) => { self.update_note = format!("Version {v} is available, but the app couldn't download it for you."); self.update = Some((v, Stage::ByHand)) }
                News::Undone(why) => { if let Some(u) = &mut self.update { u.1 = Stage::Ready } self.status = why.clone(); self.update_note = why }
                News::Installed => self.restart = true,
            },
        }
    }

    /// Called every second with the adapter's byte counters. Returns a hotspot message when one is due.
    pub fn tick(&mut self, now: Option<(u64, u64)>) -> Option<String> {
        let Some((d, u)) = now else { self.counters = None; return None };
        let mut used = 0;
        let t = date::now();
        if let Some((d0, u0, t0)) = self.counters {
            let s = ((t - t0) as f64 / 1e7).max(0.2);
            self.speeds.push_back((d.saturating_sub(d0) as f64 / s, u.saturating_sub(u0) as f64 / s));
            used = d.saturating_sub(d0) + u.saturating_sub(u0);
            if self.speeds.len() > 60 { self.speeds.pop_front(); }
        }
        self.counters = Some((d, u, t));
        self.count_session(used)
    }

    pub fn demo_speeds(&mut self) {
        for i in 0..60 { let x = i as f64; self.speeds.push_back((MB * (2.4 + 1.5 * (x / 6.0).sin() + (x / 2.3).cos() * 0.5), MB * (0.5 + 0.3 * (x / 4.0).cos()))) }
        self.counters = Some((0, 0, date::now()));
    }

    // ---- input ----

    pub fn hit(&self, p: (f32, f32)) -> Option<usize> { self.zones.iter().rposition(|z| z.r.has(p)) }
    pub fn limit_is_open(&self) -> bool { self.page == Page::Overview && self.limit_open }
    pub fn insights_ready(&self) -> bool { self.insights.is_some() }
    pub fn detail_ready(&self) -> bool { self.detail.as_ref().is_some_and(|d| Some(&d.0) == self.open.as_ref() && d.1 == self.net) }

    /// True once, when an export that was waiting for the apps can go ahead.
    pub fn export_due(&mut self) -> bool { self.loaded && std::mem::take(&mut self.export_waits) }

    /// Once a second: puts the button back a moment after a refresh. True if the window needs a new picture.
    pub fn second(&mut self) -> bool {
        let Some(j) = &self.job else { return false };
        if j.ended > 0 && date::now() - j.ended > 12_000_000 { self.job = None }
        true
    }

    /// Worth leaving for: older history is being read, or a refresh takes more than 3 seconds.
    fn long_wait(&self) -> bool { self.older.is_some() || self.job.as_ref().is_some_and(|j| j.ended == 0 && date::now() - j.since > 30_000_000) }

    /// What to say to someone who left, once everything has been read.
    pub fn left_note(&mut self) -> Option<String> {
        if !self.left || self.loading || self.older.is_some() || self.job.as_ref().is_some_and(|j| j.ended == 0) { return None }
        self.left = false;
        let today = sz(total(self.sum("", date::today(), i64::MAX)));
        Some(if self.job.as_ref().is_some_and(|j| !j.ok) { "Finished, but not everything could be read. Click to open.".into() } else { format!("Everything has been read. Today: {today}. Click to open.") })
    }

    // ---- movement ----

    fn glide(&self, key: &str, to: f32, quick: f32, near: f32) -> (f32, f32) { self.motion.borrow_mut().glide(key, to, quick, near) }

    /// Both ends of a sliding pill. The front end is quicker, so it stretches on the way.
    fn pill(&self, key: &str, from: f32, to: f32) -> (f32, f32) {
        let (a, b) = (format!("{key}<"), format!("{key}>"));
        let ahead = self.motion.borrow().peek(&a).is_none_or(|x| from >= x);
        let (qa, qb) = if ahead { (19.0, 30.0) } else { (30.0, 19.0) };
        (self.glide(&a, from, qa, 0.2).0, self.glide(&b, to, qb, 0.2).0)
    }

    /// A progress line. While it moves, its end leans into the direction of travel, more the faster it goes.
    #[allow(clippy::too_many_arguments)]
    fn bar(&self, s: &Shared, g: &Gfx, key: &str, r: Rect, share: f32, track: u32, color: u32) {
        g.fill(r, r.h / 2.0, track);
        let (f, v) = self.glide(key, share.clamp(0.0, 1.0), 12.0, 0.0008);
        if f <= 0.0 { return }
        let w = (r.w * f).max(r.h).min(r.w);
        let lean = (v * r.w * 0.05).clamp(-r.h * 1.4, r.h * 1.4);
        if lean.abs() < 0.5 { g.fill(rect(r.x, r.y, w, r.h), r.h / 2.0, color); return }
        self.leaning(s, g, r, w, lean, r.h / 2.0, color);
    }
    #[allow(clippy::too_many_arguments)]
    fn leaning(&self, s: &Shared, g: &Gfx, r: Rect, w: f32, lean: f32, radius: f32, color: u32) {
        let cut = g.clip_round(s, r, radius);
        let _ = g.area(s, &[(r.x, r.y), (r.x + w + lean / 2.0, r.y), (r.x + w - lean / 2.0, r.y + r.h), (r.x, r.y + r.h)], color);
        if cut { g.unclip_round() }
    }

    /// How strongly placeholders cover an area: 1 while waiting, then fading to 0 over the real content.
    /// For short waits the area just stays empty, so switching between saved views doesn't flicker.
    fn veil(&self, key: &str, ready: bool) -> f32 {
        if ready { return self.glide(key, 0.0, 14.0, 0.01).0 }
        let mut m = self.motion.borrow_mut();
        if date::now() - self.asked < 1_500_000 { m.want(50); return 1.0 }
        m.set(key, 1.0);
        if m.on { m.want(120) }
        1.0
    }
    /// Placeholder shapes on top of an area of the given color.
    fn bones(&self, g: &Gfx, v: f32, cover: Rect, back: u32, shapes: &[Rect]) {
        if v <= 0.0 { return }
        let t = self.theme();
        g.fill(cover, 0.0, fade(back, v));
        if v >= 1.0 && date::now() - self.asked < 1_500_000 { return }
        let beat = if self.motion.borrow().on { ((date::now() / 10_000 % 1600) as f32 / 1600.0 * std::f32::consts::TAU).sin() * 0.5 + 0.5 } else { 0.0 };
        for r in shapes { g.fill(*r, (r.h / 2.0).min(6.0), fade(mix(t.grid, t.hover, beat * 0.8), v)) }
    }
    /// The share for one row of a list: upper rows hand over first.
    fn row_veil(v: f32, i: usize, n: usize) -> f32 { (v * 1.5 - 0.5 * (1.0 - (i + 1) as f32 / n as f32)).clamp(0.0, 1.0) }

    /// The refresh button, which turns into its own progress bar while Windows is being read.
    fn draw_refresh(&mut self, s: &Shared, g: &Gfx, r: Rect, clip: &Rect) {
        let t = self.theme();
        let busy = self.job.as_ref().is_some_and(|j| j.ended == 0);
        let hot = !busy && self.zone(r, clip, Act::Refresh);
        let m = self.glide("job", self.job.is_some() as u32 as f32, 15.0, 0.004).0;
        let radius = 8.0 + 7.0 * m;
        g.fill(r, radius, if hot { t.base } else { t.grid });
        g.outline(r, radius, 1.0, t.base);
        g.text(s, "Refresh", r.x, r.y + 6.0, r.w, text(13), fade(t.ink, 1.0 - 2.0 * m), Align::Center);
        if m <= 0.0 { return }
        let (share, label) = match &self.job {
            Some(j) if j.ended > 0 => (1.0, if j.ok { "\u{2713}  Up to date".to_string() } else { "Not everything was read".into() }),
            Some(j) if j.total > 0 => (j.done as f32 / j.total as f32, format!("Reading {} of {}", (j.done + 1).min(j.total), j.total)),
            Some(_) => (0.0, "Reading...".into()),
            None => (1.0, String::new()),
        };
        let (f, v) = self.glide("job share", share, 9.0, 0.001);
        let lean = (v * r.w * 0.09).clamp(-16.0, 16.0);
        let ink = fade(t.ink, 2.0 * m - 1.0);
        g.text(s, &label, r.x, r.y + 6.0, r.w, text(13), ink, Align::Center);
        if f <= 0.0 { return }
        self.leaning(s, g, r, r.w * f, lean, radius, fade(ACCENT, m));
        // The same words in white where the bar has passed.
        g.clip(rect(r.x, r.y, r.w * f, r.h));
        g.text(s, &label, r.x, r.y + 6.0, r.w, text(13), fade(WHITE, 2.0 * m - 1.0), Align::Center);
        g.unclip();
    }

    /// A new version nobody has been told about yet.
    pub fn update_due(&mut self) -> Option<String> {
        let (v, stage) = self.update.clone().filter(|u| matches!(u.1, Stage::Ready | Stage::ByHand))?;
        if self.settings.get("updateTold") == Some(v.as_str()) { return None }
        let _ = self.settings.set("updateTold", Some(v.clone()));
        Some(if stage == Stage::Ready { format!("Version {v} is ready. Choose \"Restart to update\" in the app.") } else { format!("Version {v} is available. Open the app to get it.") })
    }

    /// The button for a new version, once there is something to do.
    fn update_button(&self) -> Option<(String, Act)> {
        match self.update.as_ref()? {
            (_, Stage::Ready) => Some(("Restart to update".into(), Act::Restart)),
            (v, Stage::ByHand) => Some((format!("Get version {v}"), Act::GetUpdate)),
            _ => None,
        }
    }

    /// How much of an app is blocked: None if it can't be blocked here at all.
    fn block_state(&self, a: &App) -> Option<(usize, usize)> {
        let exes = a.exes.iter().filter(|e| blockable(e));
        let n = exes.clone().count();
        let b = self.blocked.as_ref()?;
        (n > 0).then(|| (exes.filter(|e| b.paths.contains(&e.to_lowercase())).count(), n))
    }
    /// The bar or square of the graph at a point.
    pub fn cell(&self, p: (f32, f32)) -> Option<(usize, usize)> {
        let (r, cols, rows) = self.grid;
        self.chart.has(p).then(|| (((p.0 - r.x) / r.w * cols as f32) as usize, ((p.1 - r.y) / r.h * rows as f32) as usize))
    }

    fn thumb(&self, i: usize) -> Option<Rect> {
        let p = &self.panels[i];
        if p.content <= p.r.h + 0.5 { return None }
        let h = (p.r.h * p.r.h / p.content).max(28.0);
        Some(rect(p.r.x + p.r.w - 6.0, p.r.y + (p.r.h - h) * p.scroll / (p.content - p.r.h), 6.0, h))
    }

    pub fn press(&mut self, p: (f32, f32)) -> bool {
        for i in 0..3 {
            if let Some(t) = self.thumb(i) { if rect(t.x - 4.0, t.y, t.w + 8.0, t.h).has(p) { self.drag = Some((i, p.1, self.panels[i].scroll)); return true } }
        }
        false
    }
    pub fn release(&mut self) { self.drag = None }
    pub fn dragging(&mut self, y: f32) -> bool {
        let Some((i, y0, s0)) = self.drag else { return false };
        let th = self.thumb(i).map_or(1.0, |t| t.h);
        let p = &mut self.panels[i];
        p.scroll = (s0 + (y - y0) * (p.content - p.r.h) / (p.r.h - th).max(1.0)).clamp(0.0, (p.content - p.r.h).max(0.0));
        true
    }

    pub fn wheel(&mut self, by: f32) {
        let i = (0..3).find(|i| self.panels[*i].r.has(self.mouse)).unwrap_or(2);
        self.scroll(i, by);
    }
    pub fn scroll(&mut self, i: usize, by: f32) {
        let p = &mut self.panels[i];
        p.scroll = (p.scroll + by).clamp(0.0, (p.content - p.r.h).max(0.0));
    }

    pub fn click(&mut self, p: (f32, f32)) -> Ask {
        self.focus = None;
        match self.hit(p) { Some(i) => { let a = self.zones[i].act.clone(); self.run(a) } None => { self.typing = None; Ask::Nothing } }
    }

    pub fn tab(&mut self, back: bool) {
        let n = self.zones.len();
        if n == 0 { return }
        let i = match self.focus.as_ref().and_then(|f| self.zones.iter().position(|z| z.act == *f)) { None => if back { n - 1 } else { 0 }, Some(i) => if back { (i + n - 1) % n } else { (i + 1) % n } };
        self.focus = Some(self.zones[i].act.clone());
        self.typing = if let Act::Field(f) = self.zones[i].act { Some(f) } else { None };
        self.caret = date::now();
    }

    pub fn enter(&mut self) -> Ask {
        match self.typing { Some(SEARCH) => return Ask::Nothing, Some(_) => return self.run(Act::Save), None => {} }
        match self.focus.clone().filter(|f| self.zones.iter().any(|z| z.act == *f)) { Some(a) => self.run(a), None => Ask::Nothing }
    }

    /// Is the text cursor in its visible half? Also asks for a picture at the next change.
    fn caret_on(&self, now: i64) -> bool {
        if !self.active { return false }
        if self.blink == u32::MAX { return true }
        let (since, half) = ((now - self.caret).max(0) / 10_000, self.blink.max(100) as i64);
        self.motion.borrow_mut().want((half - since % half) as u32 + 5);
        since / half % 2 == 0
    }

    pub fn typed(&mut self, c: char) {
        let Some(f) = self.typing else { return };
        self.caret = date::now();
        if f == SEARCH {
            if c == '\u{8}' { self.search.pop(); } else if !c.is_control() && self.search.chars().count() < 40 { self.search.push(c) }
            self.panels[2].scroll = 0.0;
            return;
        }
        if c == '\u{8}' { self.fields[f].pop(); }
        else if (c.is_ascii_digit() || (c == '.' && f == 0)) && self.fields[f].len() < 7 { self.fields[f].push(c) }
    }

    pub fn run(&mut self, a: Act) -> Ask {
        if !matches!(a, Act::Field(_)) { self.typing = None }
        self.caret = date::now();
        match a {
            Act::Period(p) => { self.period = p; self.panels[2].scroll = 0.0; self.load(false) }
            Act::Net(n) => {
                if self.page == Page::Settings { self.page = Page::Overview }
                self.net = if self.net == n { String::new() } else { n }; // a second click goes back to all
                self.limit_open = false; self.panels[2].scroll = 0.0; self.load(false) }
            Act::Table => self.table = !self.table,
            Act::Limit => {
                self.limit_open = !self.limit_open;
                let l = self.settings.limit(&self.net);
                self.fields = [if l > 0.0 { short_num(l) } else { String::new() }, self.settings.cycle_day().to_string()];
                self.help = format!("The limit is for {}; the start day is for every network. Leave the limit empty to remove it. You get a warning at 80% and 100%, but your internet keeps working.", self.who());
                if self.limit_open { self.typing = Some(0) }
            }
            Act::Field(f) => self.typing = Some(f),
            Act::Save => self.save(),
            Act::App(n) => { self.open = if self.open.as_ref() == Some(&n) { None } else { Some(n) }; self.block_note.clear(); self.ask_detail() }
            Act::Refresh => self.load(true),
            Act::ClearSearch => self.search.clear(),
            Act::Page(p) => {
                self.page = p;
                self.limit_open = false;
                self.help.clear();
                self.panels[1].scroll = 0.0;
                self.ask_insights();
            }
            Act::Week(n) => { self.week = (self.week + 7 * n).clamp(date::monday(self.since().min(date::today())), date::monday(date::today())); self.ask_insights() }
            Act::StartDay(n) => {
                let d = (self.settings.cycle_day() as i32 + n).clamp(1, 28);
                let _ = self.settings.set("cycleDay", Some(d.to_string()));
                if matches!(self.period, Period::Cycle | Period::Last) { self.load(false) }
            }
            Act::Hotspot(v) => if let Some(n) = &self.snap.current { let _ = self.settings.set(&format!("hotspot:{n}"), (v != "auto").then(|| v.into())); }
            Act::Leave => return Ask::Leave,
            Act::Folder => return Ask::Folder,
            Act::Set(k, v) => {
                self.help = self.settings.set(k, Some(v.into())).err().map_or(String::new(), |e| format!("Couldn't save: {e}"));
                return Ask::Changed;
            }
            Act::Toggle(k, default) => {
                let on = !self.settings.on(k, default);
                return self.run(Act::Set(k, if on { "1" } else { "0" }));
            }
            Act::Startup => return Ask::Startup,
            Act::Export if !self.loaded => { self.export_waits = true; self.status = "The export opens as soon as the apps are read...".into() }
            Act::Export => return Ask::Export,
            Act::Block(name, on) => if let Some(a) = self.apps.iter().find(|a| a.name == name) {
                self.block_note = "Waiting for your permission in Windows...".into();
                return Ask::Block(on, a.exes.iter().filter(|e| blockable(e)).cloned().collect());
            }
            Act::Unblock(p) => { self.block_note = "Waiting for your permission in Windows...".into(); return Ask::Block(false, vec![p]) }
            Act::CheckUpdate => { self.update_note = "Asking GitHub...".into(); return Ask::CheckUpdate }
            Act::GetUpdate => return Ask::GetUpdate,
            Act::Restart => if let Some(u) = self.update.as_mut().filter(|u| u.1 == Stage::Ready) {
                u.1 = Stage::Installing;
                self.update_note = "Updating...".into();
                return Ask::Restart;
            }
            Act::WinSettings => return Ask::WinSettings,
            Act::Min => return Ask::Min,
            Act::Max => return Ask::Max,
            Act::Close => return Ask::Close,
        }
        Ask::Nothing
    }

    fn save(&mut self) {
        let t = self.fields[0].trim().to_string();
        let gb = t.parse::<f64>().ok().filter(|g| *g > 0.0);
        let day = self.fields[1].parse::<u32>().ok().filter(|d| (1..=28).contains(d));
        let (true, Some(day)) = (t.is_empty() || gb.is_some(), day) else {
            self.help = "Enter the limit as a number of GB, and a day from 1 to 28.".into();
            return;
        };
        let key = format!("limit:{}", self.net);
        if let Err(e) = self.settings.set(&key, gb.map(|g| g.to_string())).and_then(|_| self.settings.set("cycleDay", Some(day.to_string()))) {
            self.help = format!("Couldn't save: {e}");
            return;
        }
        let _ = self.settings.set(&format!("alert:{}", self.net), None); // a new limit warns afresh
        self.limit_open = false;
        if matches!(self.period, Period::Cycle | Period::Last) { self.load(false) }
    }

    fn who(&self) -> &str { if self.net.is_empty() { "all networks together" } else { &self.net } }

    fn used(&self, net: &str) -> u64 { total(self.sum(net, self.cycle_start(), date::today())) }

    /// Limits that have just passed 80% or 100%. Each is reported once per cycle, even after a restart.
    pub fn alerts(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.ready() || !self.settings.on("alerts", true) { return out }
        let cycle = self.cycle_start();
        for net in self.settings.limits() {
            let (used, lim) = (self.used(&net), self.settings.limit(&net));
            if lim <= 0.0 { continue }
            let share = used as f64 / (lim * GB);
            let level = if share >= 1.0 { 100 } else if share >= 0.8 { 80 } else { continue };
            if self.settings.alerted(&net).is_some_and(|(c, l)| c == cycle && l >= level) { continue }
            let _ = self.settings.set(&format!("alert:{net}"), Some(format!("{cycle}:{level}")));
            let who = if net.is_empty() { "All networks" } else { &net };
            out.push(format!("{who}: {} of {} GB used ({:.0}%). Resets {}.", sz(used), short_num(lim), share * 100.0, date::short(date::add_month(cycle, 1))));
        }
        out
    }

    pub fn tip(&self) -> String {
        if self.ready() { format!("Data Usage\nToday: {}", sz(total(self.sum("", date::today(), i64::MAX)))) } else { "Data Usage".into() }
    }

    /// The current view as a spreadsheet, with a suggested file name.
    pub fn csv(&self) -> (String, String) {
        let (from, to) = self.range();
        let mb = |b: u64| format!("{:.2}", b as f64 / MB);
        let mut t = String::from("\u{feff}Type,Name,Downloaded (MB),Uploaded (MB),Total (MB)\r\n");
        let mut row = |kind: &str, name: &str, b: Bytes| t += &format!("{kind},{},{},{},{}\r\n", cell(name), mb(b.0), mb(b.1), mb(total(b)));
        let kind = if self.period == Period::Today { "Hour" } else if self.by_month() { "Month" } else { "Day" };
        for (i, b) in self.buckets().iter().enumerate() { if self.period != Period::Today || i <= date::hour() { row(kind, &b.key, b.b) } }
        for a in &self.apps { row("App", &a.name, a.use_) }
        let who = if self.net.is_empty() { "all networks" } else { &self.net };
        let name: String = format!("Data usage {who} {} to {}.csv", date::iso(from), date::iso(to)).chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
        (name, t)
    }

    pub fn limit_text(&self) -> (f64, String) {
        let lim = self.settings.limit(&self.net);
        if lim <= 0.0 { return (-1.0, format!("No limit set for {}.", self.who())) }
        let from = self.cycle_start();
        let used = self.used(&self.net);
        let share = used as f64 / (lim * GB);
        let state = if share >= 1.0 { "\u{26a0} Over the limit: " } else if share >= 0.8 { "\u{26a0} Close to the limit: " } else { "\u{2713} " };
        let end = date::add_month(from, 1);
        let days = date::today() - from + 1;
        // Too early in the cycle, one busy day would make the estimate silly.
        let pace = if days >= 3 { format!(" At this pace: about {} by then.", size(used as f64 / days as f64 * (end - from) as f64)) } else { String::new() };
        (share, format!("{state}{} of {} GB used ({:.0}%) for {} since {}. Resets {}.{pace}", sz(used), short_num(lim), share * 100.0, self.who(), date::short(from), date::short(end)))
    }

    // ---- drawing ----

    fn zone(&mut self, r: Rect, clip: &Rect, act: Act) -> bool {
        let r = r.cut(clip);
        if r.w <= 0.0 || r.h <= 0.0 { return false }
        let hot = r.has(self.mouse) && self.drag.is_none();
        self.zones.push(Zone { r, act });
        hot
    }

    #[allow(clippy::too_many_arguments)]
    fn button(&mut self, s: &Shared, g: &Gfx, r: Rect, clip: &Rect, label: &str, act: Act) {
        let t = self.theme();
        let main = matches!(act, Act::Save | Act::GetUpdate | Act::Restart);
        let hot = self.zone(r, clip, act);
        g.fill(r, 8.0, if main { ACCENT } else if hot { t.base } else { t.grid });
        if !main { g.outline(r, 8.0, 1.0, t.base) }
        let icon = label.starts_with(|c: char| ('\u{e000}'..'\u{f8ff}').contains(&c));
        g.text(s, label, r.x, r.y + (r.h - if icon { 12.0 } else { 17.5 }) / 2.0, r.w, if icon { symbol(12) } else { text(13) }, if main { WHITE } else { t.ink }, Align::Center);
    }

    fn card(&self, g: &Gfx, r: Rect) { let t = self.theme(); g.fill(r, 14.0, t.card); g.outline(r, 14.0, 1.0, t.line) }

    fn finish_panel(&mut self, g: &Gfx, i: usize, r: Rect, content: f32) {
        let p = &mut self.panels[i];
        p.r = r; p.content = content;
        p.scroll = p.scroll.clamp(0.0, (content - r.h).max(0.0));
        if let Some(t) = self.thumb(i) { g.fill(t, 3.0, self.theme().base) }
    }

    pub fn draw(&mut self, s: &Shared, g: &Gfx, w: f32, h: f32) {
        let t = self.theme();
        let all = rect(0.0, 0.0, w, h);
        self.zones.clear();
        self.motion.borrow_mut().begin(date::now());
        g.fill(all, 0.0, t.page);
        self.draw_side(s, g, h);
        self.motion.borrow_mut().in_side(false);

        let x = SIDE + 24.0;
        let right = w - 24.0;
        match self.page { Page::Overview => self.draw_view(s, g, &all, x, right, h), Page::Insights => self.draw_insights(s, g, x, right, h), Page::Settings => self.draw_settings(s, g, x, right, h) }

        for (i, (a, icon)) in [(Act::Min, "\u{e921}"), (Act::Max, if self.maximized { "\u{e923}" } else { "\u{e922}" }), (Act::Close, "\u{e8bb}")].into_iter().enumerate() {
            let r = rect(w - 46.0 * (3 - i) as f32, 0.0, 46.0, 34.0);
            let hot = self.zone(r, &all, a);
            if hot { g.fill(r, 0.0, if i == 2 { BAD } else { t.hover }) }
            g.text(s, icon, r.x, 12.0, r.w, symbol(10), if hot && i == 2 { WHITE } else if hot { t.ink } else { t.ink2 }, Align::Center);
        }
        if let Some(z) = self.focus.as_ref().and_then(|f| self.zones.iter().find(|z| z.act == *f)) { g.outline(rect(z.r.x - 1.0, z.r.y - 1.0, z.r.w + 2.0, z.r.h + 2.0), 9.0, 2.0, t.down) }
    }

    /// Draws only the sidebar again, for movement that is only there.
    pub fn draw_side_only(&mut self, s: &Shared, g: &Gfx, h: f32) {
        let mut rest = std::mem::take(&mut self.zones);
        rest.retain(|z| z.r.x >= SIDE);
        self.motion.borrow_mut().begin_side(date::now());
        g.clip(rect(0.0, 0.0, SIDE, h));
        self.draw_side(s, g, h);
        g.unclip();
        self.motion.borrow_mut().in_side(false);
        self.zones.append(&mut rest);
    }

    /// A row of choices where one is picked.
    fn switch(&mut self, s: &Shared, g: &Gfx, sr: Rect, clip: &Rect, options: impl Iterator<Item = ((String, Act, bool), f32)>) {
        let t = self.theme();
        g.fill(sr, 11.0, t.card);
        g.outline(sr, 11.0, 1.0, t.line);
        let list: Vec<_> = options.collect();
        let mut px = 3.0;
        let mut at = None;
        for ((_, _, on), pw) in &list { if *on { at = Some((px, px + pw)) } px += pw }
        let pill = match (at, list.first()) { (Some((a, b)), Some(((_, act, _), _))) => self.pill(&format!("{act:?}"), a, b), _ => (0.0, 0.0) };
        let mut px = sr.x + 3.0;
        let mut words = Vec::new();
        for ((name, act, on), pw) in list {
            let r = rect(px, sr.y + 3.0, pw, sr.h - 6.0);
            let rolls = act == Act::StartDay(0);
            let hot = self.zone(r, clip, act);
            if hot && !on { g.fill(r, 8.0, t.hover) }
            words.push((name, r, hot, rolls));
            px += pw;
        }
        if at.is_some() { g.fill(rect(sr.x + pill.0, sr.y + 3.0, pill.1 - pill.0, sr.h - 6.0), 8.0, ACCENT) }
        for (name, r, hot, rolls) in words {
            if let (true, Ok(n)) = (rolls, name.parse::<f32>()) {
                // Numbers in a row that slides past: a higher one comes in from the right, a lower one from the left.
                let at = self.glide("day", n, 15.0, 0.004).0;
                g.clip(r);
                for k in [at.floor(), at.floor() + 1.0] {
                    let off = k - at;
                    if off.abs() < 1.0 { g.text(s, &format!("{k}"), r.x + off * r.w, r.y + (r.h - 17.0) / 2.0, r.w, text(13), WHITE, Align::Center); }
                }
                g.unclip();
                continue;
            }
            // White only as far as the pill is under the word.
            let under = ((sr.x + pill.1).min(r.x + r.w) - (sr.x + pill.0).max(r.x)).max(0.0) / r.w;
            g.text(s, &name, r.x, r.y + (r.h - 17.0) / 2.0, r.w, text(13), mix(if hot { t.ink } else { t.ink2 }, WHITE, under), Align::Center);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_view(&mut self, s: &Shared, g: &Gfx, all: &Rect, x: f32, right: f32, h: f32) {
        let t = self.theme();
        let (from, to) = self.range();
        // period switch
        let widths = [56.0, 56.0, 64.0, 84.0, 84.0, 38.0];
        let sw = widths.iter().sum::<f32>() + 6.0;
        let sr = rect(right - sw, 46.0, sw, 37.0);
        let periods = [(Period::Today, "Today"), (Period::Week, "7 days"), (Period::Month, "30 days"), (Period::Cycle, "This month"), (Period::Last, "Last month"), (Period::All, "All")];
        let now = self.period;
        self.switch(s, g, sr, all, periods.into_iter().map(|(p, name)| (name.to_string(), Act::Period(p), p == now)).zip(widths));
        let head = if self.net.is_empty() { "All networks".to_string() } else { self.net.clone() };
        g.text(s, &head, x, 41.0, sr.x - x - 16.0, title(24), t.ink, Align::Left);
        let mut span = match self.period {
            Period::Today => "Today so far".into(),
            Period::Last => format!("{} to {}", date::long(from), date::long(to)),
            Period::All => format!("Since {} {}", date::long(from), date::civil(from).0),
            _ => format!("{} to today", date::long(from)),
        };
        if self.ready() && self.since() > from && self.since() != i64::MAX { span += &format!(". History starts {}", date::short(self.since())) }
        g.text(s, &span, x, 73.0, sr.x - x - 16.0, text(13), t.ink2, Align::Left);

        let (top, room) = (108.0, h - 108.0 - 22.0);
        let lw = ((right - x - 16.0) * 17.0 / 27.0).floor();
        self.draw_main(s, g, rect(x, top, lw, room));
        self.draw_apps(s, g, rect(x + lw + 16.0, top, right - x - lw - 16.0, room));
    }

    fn draw_side(&mut self, s: &Shared, g: &Gfx, h: f32) {
        let t = self.theme();
        let (from, to) = self.range();
        self.motion.borrow_mut().in_side(true);
        g.fill(rect(0.0, 0.0, SIDE, h), 0.0, t.side);
        g.fill(rect(SIDE - 1.0, 0.0, 1.0, h), 0.0, t.line);
        if let Some(l) = &self.logo { g.icon(l, rect(22.0, 18.0, 32.0, 32.0)) }
        g.text(s, "Data Usage", 65.0, 23.0, 170.0, bold(16), t.ink, Align::Left);
        let side = rect(0.0, 0.0, SIDE, h);
        let place = 66.0 + 36.0 * match self.page { Page::Overview => 0.0, Page::Insights => 1.0, Page::Settings => 2.0 };
        let nav = self.pill("nav", place, place + 34.0);
        g.fill(rect(14.0, nav.0, 219.0, nav.1 - nav.0), 9.0, t.sel);
        for (i, (p, icon, name)) in [(Page::Overview, "\u{e80f}", "Overview"), (Page::Insights, "\u{e9d2}", "Insights"), (Page::Settings, "\u{e713}", "Settings")].into_iter().enumerate() {
            let r = rect(14.0, 66.0 + 36.0 * i as f32, 219.0, 34.0);
            let hot = self.zone(r, &side, Act::Page(p));
            let on = self.page == p;
            if hot && !on { g.fill(r, 9.0, t.hover) }
            g.text(s, icon, r.x + 10.0, r.y + 9.5, 20.0, symbol(15), if on { t.down } else { t.ink2 }, Align::Left);
            g.text(s, name, r.x + 36.0, r.y + 8.0, 160.0, text(13), t.ink, Align::Left);
        }
        g.text(s, "Networks", 24.0, 187.0, 100.0, text(12), t.ink2, Align::Left);
        if !self.net.is_empty() {
            let r = rect(162.0, 182.0, 71.0, 24.0);
            let hot = self.zone(r, &side, Act::Net(String::new()));
            if hot { g.fill(r, 6.0, t.hover) }
            g.text(s, "Show all", r.x, 187.0, r.w - 10.0, text(12), t.down, Align::Right);
        }
        g.text(s, concat!("Version ", env!("CARGO_PKG_VERSION")), 24.0, h - 28.0, 200.0, text(12), t.ink2, Align::Left);
        self.draw_refresh(s, g, rect(14.0, h - 66.0, 219.0, 30.0), &side);
        let status = match self.settings.refresh() {
            n if n > 0 && self.status.starts_with("Updated") => format!("{}, every {}", self.status, if n < 60 { format!("{n} s") } else { format!("{} min", n / 60) }),
            _ => self.status.clone(),
        };
        let status = self.older.map_or(status, |(a, b)| format!("Reading older history: {a} of {b} parts"));
        let mut sh = s.wrapped_height(&status, text(12), 205.0);
        g.wrap(s, &status, 24.0, h - 76.0 - sh, 205.0, text(12), t.ink2);
        if let Some((a, b)) = self.older {
            sh += 14.0;
            self.bar(s, g, "older", rect(24.0, h - 76.0 - sh, 199.0, 6.0), a as f32 / b as f32, t.grid, t.down);
        }
        if self.long_wait() {
            sh += 40.0;
            self.button(s, g, rect(14.0, h - 76.0 - sh, 219.0, 30.0), &side, "Leave and get notified", Act::Leave);
        }
        if let Some((label, act)) = self.update_button() {
            sh += 40.0;
            self.button(s, g, rect(14.0, h - 76.0 - sh, 219.0, 30.0), &side, &label, act);
        }

        let r = rect(14.0, 208.0, 226.0, (h - 90.0 - sh - 208.0).max(40.0));
        let mut nets: Vec<(String, u64)> = self.snap.nets.iter().map(|n| (n.0.clone(), total(sum(&n.1, from, to)))).filter(|n| n.1 > 0 || n.0 == self.net || Some(&n.0) == self.snap.current.as_ref()).collect();
        nets.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let all = nets.iter().map(|n| n.1).sum::<u64>().max(1) as f64;
        g.clip(r);
        let mut y = r.y - self.panels[0].scroll;
        for (n, b) in nets {
            let live = Some(&n) == self.snap.current.as_ref();
            let row = rect(r.x, y, 219.0, 58.0);
            let hot = self.zone(row, &r, Act::Net(n.clone()));
            if n == self.net { g.fill(row, 9.0, t.sel) } else if hot { g.fill(row, 9.0, t.hover) }
            let (x, w, share) = (row.x + 10.0, 199.0, b as f64 / all);
            let known = self.ready();
            let aw = g.text(s, &if known { sz(b) } else { "\u{2026}".into() }, x, row.y + 6.0, w, text(13), t.ink, Align::Right);
            g.text(s, &n, x, row.y + 6.0, w - aw - 10.0, text(13), t.ink, Align::Left);
            self.bar(s, g, &format!("net:{n}"), rect(x, row.y + 28.0, w, 5.0), share as f32, t.grid, t.down);
            let part = if !known { String::new() } else if share > 0.0 && share < 0.01 { "Under 1% of total".into() } else { format!("{:.0}% of total", share * 100.0) };
            let mut tx = x;
            if live {
                g.fill(rect(x, row.y + 42.0, 6.0, 6.0), 3.0, GOOD);
                tx += 11.0 + g.text(s, if self.hotspot() { "Hotspot" } else { "Connected" }, x + 11.0, row.y + 37.0, 90.0, text(11), t.ink2, Align::Left);
            }
            g.text(s, &part, tx, row.y + 37.0, x + w - tx, text(11), t.ink2, if live { Align::Right } else { Align::Left });
            y += row.h + 2.0;
        }
        let v = self.veil("nets", self.ready());
        for i in 0..4 {
            let q = rect(r.x, r.y + 60.0 * i as f32, 219.0, 60.0);
            self.bones(g, Self::row_veil(v, i, 4), q, t.side, &[rect(q.x + 10.0, q.y + 9.0, 92.0 - 9.0 * (i % 3) as f32, 12.0), rect(q.x + 161.0, q.y + 9.0, 48.0, 12.0), rect(q.x + 10.0, q.y + 28.0, 199.0, 5.0), rect(q.x + 10.0, q.y + 40.0, 62.0, 9.0)]);
        }
        g.unclip();
        let content = y + self.panels[0].scroll - r.y;
        self.finish_panel(g, 0, r, content);
    }

    fn by_month(&self) -> bool { let (from, to) = self.range(); self.period == Period::All && to - from > 62 }

    fn buckets(&self) -> Vec<Bucket> {
        let (from, to) = self.range();
        if self.period == Period::Today {
            let add = |h: usize| self.snap.nets.iter().filter(|n| self.net.is_empty() || n.0 == self.net).filter_map(|n| n.2.get(&from)).fold((0, 0), |a, d| (a.0 + d[h].0, a.1 + d[h].1));
            return (0..24).map(|h| Bucket { key: format!("{} {h:02}:00", date::iso(from)), label: date::hour_name(h), tip: format!("{} to {}", date::hour_name(h), date::hour_name(h + 1)), b: add(h) }).collect();
        }
        if self.by_month() {
            let (y, m, _) = date::civil(from);
            let mut out = Vec::new();
            let mut d = date::from_civil(y, m, 1);
            while d <= to {
                let next = date::add_month(d, 1);
                out.push(Bucket { key: date::iso(d)[..7].into(), label: date::month_short(d), tip: date::month_name(d), b: self.sum(&self.net, d, next - 1) });
                d = next;
            }
            return out;
        }
        (from..=to).map(|d| Bucket { key: date::iso(d), label: date::short(d), tip: date::weekday(d), b: self.sum(&self.net, d, d) }).collect()
    }

    fn compare(&self, now: u64) -> String {
        let (from, to) = self.range();
        let (a, b, name) = match self.period {
            Period::Today => return format!("Yesterday, full day: {}", sz(total(self.sum(&self.net, from - 1, from - 1)))),
            Period::All => return String::new(),
            Period::Cycle => { let a = date::add_month(from, -1); (a, (a + to - from).min(from - 1), "the same days last month".to_string()) }
            Period::Last => (date::add_month(from, -1), from - 1, "the month before".into()),
            _ => (from - (to - from + 1), from - 1, format!("the {} days before", to - from + 1)),
        };
        let before = total(self.sum(&self.net, a, b));
        // Comparing with days that were never recorded would mislead.
        if before == 0 || self.since() > a { return String::new() }
        let c = (now as f64 - before as f64) * 100.0 / before as f64;
        let span = format!("{name} ({})", sz(before));
        if c.abs() < 1.0 { format!("About the same as {span}") } else { format!("{:.0}% {} than {span}", c.abs(), if c > 0.0 { "more" } else { "less" }) }
    }

    fn draw_main(&mut self, s: &Shared, g: &Gfx, r: Rect) {
        let t = self.theme();
        let view = rect(r.x, r.y, r.w + 14.0, r.h);
        g.clip(view);
        let y0 = r.y - self.panels[1].scroll;
        let (from, to) = self.range();
        let buckets = self.buckets();
        let used = self.sum(&self.net, from, to);
        let ready = self.ready();
        let shown: Vec<&Bucket> = buckets.iter().rev().filter(|b| total(b.b) > 0).collect();
        let plot = if self.table { 24.0 * (shown.len() + 1) as f32 } else { 210.0 };
        let c = rect(r.x, y0, r.w, 172.0 + plot + 18.0);
        self.card(g, c);
        let (x, iw) = (c.x + 23.0, c.w - 46.0);
        g.text(s, &if ready { sz(total(used)) } else { "\u{2026}".into() }, x, c.y + 11.0, iw - 190.0, title(46), t.ink, Align::Left);
        if ready { g.text(s, &self.compare(total(used)), x, c.y + 72.0, iw, text(13), t.ink2, Align::Left); }
        self.button(s, g, rect(c.x + c.w - 128.0, c.y + 19.0, 106.0, 30.0), &view, if self.table { "Show as graph" } else { "Show as table" }, Act::Table);
        self.button(s, g, rect(c.x + c.w - 204.0, c.y + 19.0, 68.0, 30.0), &view, "Export", Act::Export);
        let today = self.period == Period::Today;
        let n = if today { date::hour() + 1 } else { (to - from.max(self.since().min(to)) + 1) as usize };
        let month = self.by_month();
        let peak = buckets.iter().max_by_key(|b| total(b.b)).filter(|b| total(b.b) > 0);
        let stats = [
            ("Downloaded", sz(used.0), Some(t.down)), ("Uploaded", sz(used.1), Some(t.up)),
            (if today { "Hourly average" } else { "Daily average" }, size(total(used) as f64 / n as f64), None),
            (if today { "Busiest hour" } else if month { "Busiest month" } else { "Busiest day" }, peak.map_or("None".into(), |b| b.label.clone()), None),
        ];
        for (i, (label, value, color)) in stats.into_iter().enumerate() {
            let sx = x + iw / 4.0 * i as f32;
            let mut lx = sx;
            if let Some(k) = color { g.fill(rect(sx, c.y + 111.0, 9.0, 9.0), 2.0, k); lx += 15.0 }
            g.text(s, label, lx, c.y + 106.0, iw / 4.0 - 16.0, text(13), t.ink2, Align::Left);
            if ready { g.text(s, &value, sx, c.y + 126.0, iw / 4.0 - 6.0, bold(17), t.ink, Align::Left); }
        }
        let area = rect(x, c.y + 172.0, iw, plot);
        if self.table {
            self.chart = Rect::default();
            let cols = |g: &Gfx, y: f32, v: [&str; 4], k: u32| for (i, v) in v.into_iter().enumerate() {
                g.text(s, v, x + iw / 4.0 * i as f32, y, iw / 4.0, text(13), k, if i == 0 { Align::Left } else { Align::Right });
            };
            cols(g, area.y, [if today { "Hour" } else if month { "Month" } else { "Day" }, "Total", "Downloaded", "Uploaded"], t.ink2);
            for (i, b) in shown.iter().enumerate() { cols(g, area.y + 24.0 * (i + 1) as f32, [&b.tip, &sz(total(b.b)), &sz(b.b.0), &sz(b.b.1)], t.ink) }
        } else {
            self.chart = rect(area.x + 52.0, area.y, area.w - 52.0, area.h).cut(&view);
            self.grid = (rect(area.x + 52.0, area.y, area.w - 52.0, area.h), buckets.len(), 1);
            self.draw_chart(s, g, area, &buckets);
        }
        let v = self.veil("main", ready);
        if v > 0.0 {
            self.bones(g, v, rect(x, c.y + 12.0, iw - 186.0, 82.0), t.card, &[rect(x, c.y + 24.0, 190.0, 38.0), rect(x, c.y + 75.0, 236.0, 12.0)]);
            for i in 0..4 { let sx = x + iw / 4.0 * i as f32; self.bones(g, v, rect(sx, c.y + 126.0, iw / 4.0, 26.0), t.card, &[rect(sx, c.y + 131.0, 74.0, 15.0)]) }
            let (n, base) = (18, area.y + 188.0);
            let step = (iw - 52.0) / n as f32;
            let bars: Vec<Rect> = (0..n).map(|i| { let bh = 62.0 + 34.0 * (i as f32 * 0.9).sin(); rect(area.x + 52.0 + step * i as f32 + step * 0.16, base - bh, step * 0.68, bh) }).collect();
            self.bones(g, v, area, t.card, if self.table { &[] } else { &bars });
        }

        let y = c.y + c.h + 16.0;
        let cw = (r.w - 16.0) / 2.0;
        let (share, note) = self.limit_text();
        let nh = s.wrapped_height(&note, text(13), cw - 46.0);
        let mut lh = 62.0 + if share >= 0.0 { 18.0 } else { 0.0 } + nh + 18.0;
        let hh = if self.limit_open { s.wrapped_height(&self.help, text(12), cw - 46.0) } else { 0.0 };
        if self.limit_open { lh += 134.0 + hh }
        let row = lh.max(168.0);
        self.draw_limit(s, g, rect(r.x, y, cw, row), &view, share, &note, nh);
        self.live = (rect(r.x + cw + 16.0, y, cw, row), rect(r.x, r.y, r.w, r.h));
        self.draw_live(s, g, self.live.0);
        g.unclip();
        self.finish_panel(g, 1, view, y + row - y0);
    }

    fn draw_chart(&self, s: &Shared, g: &Gfx, a: Rect, bs: &[Bucket]) {
        let t = self.theme();
        let (x0, h, y0) = (a.x + 52.0, a.h - 40.0, a.y + a.h - 22.0);
        let band = ((a.w - 52.0) / bs.len() as f32).max(1.0);
        let bw = (band * 0.68).clamp(2.0, 24.0);
        let peak = bs.iter().map(|b| total(b.b)).max().unwrap_or(0);
        let max = nice_max(peak as f64);
        for i in 0..3 {
            let y = (y0 - h * i as f32 / 2.0).round();
            g.fill(rect(x0, y, a.w - 52.0, 1.0), 0.0, if i == 0 { t.base } else { t.grid });
            let v = max * i as f64 / 2.0;
            let label = if i == 0 { "0".into() } else if v >= GB { short_num(v / GB) + " GB" } else { short_num(v / MB) + " MB" };
            g.text(s, &label, a.x, y - 8.0, 44.0, text(11), t.ink2, Align::Right);
        }
        let hover = (self.chart.has(self.mouse) && self.drag.is_none()).then(|| (((self.mouse.0 - x0) / band) as usize).min(bs.len() - 1));
        if let Some(i) = hover { g.fill(rect(x0 + band * i as f32, y0 - h, band, h), 0.0, t.hover) }
        let every = ((52.0 / band).ceil() as usize).max(1);
        let ease = 1.0 - (1.0 - self.grow.min(1.0)).powi(3);
        let mut mark = peak;
        for (i, b) in bs.iter().enumerate() {
            let x = x0 + band * i as f32 + (band - bw) / 2.0;
            let px = |v: u64| (h as f64 * v as f64 / max) as f32 * ease;
            let (d, u) = (px(b.b.0), px(b.b.1));
            let both = d > 3.0 && u > 1.0;
            // Rounded only at the top: draw it taller and clip at the baseline.
            let col = |y: f32, ch: f32, round: bool, k: u32| {
                g.clip(rect(x, y, bw, ch));
                let rad = if round { 4f32.min(ch).min(bw / 2.0) } else { 0.0 };
                g.fill(rect(x, y, bw, ch + rad), rad, k);
                g.unclip();
            };
            if d > 0.0 { col(y0 - d, d, !both, t.down) }
            if u > 1.0 || (u > 0.0 && d < 1.0) { col(y0 - d - u, if both { u - 2.0 } else { u }.max(1.0), true, t.up) }
            let mid = x + bw / 2.0;
            let put = |txt: &str, y: f32, k: u32| { let cx = (mid - 40.0).min(a.x + a.w - 60.0).max(a.x); g.text(s, txt, cx, y, 80.0, text(11), k, Align::Center); };
            if i % every == 0 { put(&b.label, y0 + 4.0, t.ink2) }
            if hover.is_none() && peak > 0 && total(b.b) == mark { put(&sz(peak), y0 - d - u - 18.0, t.ink); mark = u64::MAX }
        }
        if let Some(i) = hover {
            let b = &bs[i];
            // Same colors and order as in the bar, top to bottom.
            let lines = [(b.tip.clone(), None), (sz(total(b.b)) + " total", None), (sz(b.b.1) + " uploaded", Some(t.up)), (sz(b.b.0) + " downloaded", Some(t.down))];
            let (tw, th) = (156.0, 80.0);
            let mut tx = x0 + band * (i + 1) as f32 + 6.0;
            if tx + tw > a.x + a.w { tx = x0 + band * i as f32 - tw - 6.0 }
            let r = rect(tx, a.y + 2.0, tw, th);
            g.fill(r, 6.0, t.card);
            g.outline(r, 6.0, 1.0, t.base);
            for (k, (l, c)) in lines.iter().enumerate() {
                let y = r.y + 6.0 + 17.0 * k as f32;
                if let Some(c) = c { g.fill(rect(r.x + 10.0, y + 4.0, 9.0, 9.0), 2.0, *c) }
                g.text(s, l, r.x + if c.is_some() { 25.0 } else { 10.0 }, y, tw - 30.0, text(12), t.ink, Align::Left);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_limit(&mut self, s: &Shared, g: &Gfx, c: Rect, view: &Rect, share: f64, note: &str, nh: f32) {
        let t = self.theme();
        self.card(g, c);
        let (x, w) = (c.x + 23.0, c.w - 46.0);
        g.text(s, "Data limit", x, c.y + 24.0, w, bold(14), t.ink, Align::Left);
        let label = if share >= 0.0 { "Change" } else { "Set limit" };
        self.button(s, g, rect(c.x + c.w - 96.0, c.y + 19.0, 73.0, 30.0), view, label, Act::Limit);
        let mut y = c.y + 59.0;
        if share >= 0.0 {
            let k = if share >= 1.0 { BAD } else if share >= 0.8 { WARN } else { GOOD };
            self.bar(s, g, "limit", rect(x, y + 2.0, w, 8.0), share.min(1.0) as f32, t.grid, k);
            y += 20.0;
        }
        g.wrap(s, note, x, y, w, text(13), t.ink2);
        let v = self.veil("limit note", self.ready());
        if v > 0.0 { self.bones(g, v, rect(x, c.y + 56.0, w, 24.0 + nh.max(18.0)), t.card, &[rect(x, c.y + 62.0, w, 8.0), rect(x, c.y + 82.0, w * 0.9, 11.0)]) }
        if !self.limit_open { return }
        y += nh + 14.0;
        for (i, (label, unit)) in [("Monthly limit", "GB"), ("Month starts on day", "")].into_iter().enumerate() {
            g.text(s, label, x, y + 5.0, w - 100.0, text(13), t.ink, Align::Left);
            let b = rect(c.x + c.w - 119.0, y, 64.0, 27.0);
            self.zone(b, view, Act::Field(i));
            let on = self.typing == Some(i);
            g.fill(b, 5.0, t.page);
            g.outline(b, 5.0, if on { 2.0 } else { 1.0 }, if on { t.down } else { t.base });
            let tw = g.text(s, &self.fields[i], b.x + 7.0, b.y + 5.0, b.w - 14.0, text(13), t.ink, Align::Left);
            if on && self.caret_on(date::now()) { g.fill(rect(b.x + 8.0 + tw, b.y + 6.0, 1.0, 15.0), 0.0, t.ink) }
            g.text(s, unit, b.x + 72.0, y + 5.0, 24.0, text(13), t.ink, Align::Left);
            y += 35.0;
        }
        self.button(s, g, rect(x, y, w, 32.0), view, "Save limit", Act::Save);
        g.wrap(s, &self.help, x, y + 40.0, w, text(12), t.ink2);
    }

    /// Redraws only the speed card, once a second.
    pub fn draw_speed(&self, s: &Shared, g: &Gfx) {
        if self.page != Page::Overview { return }
        g.clip(self.live.0.cut(&self.live.1));
        g.fill(self.live.0, 0.0, self.theme().page);
        self.draw_live(s, g, self.live.0);
        g.unclip();
    }

    /// False until there are numbers to show, so an empty start never looks like "0 KB used".
    pub fn ready(&self) -> bool { self.loaded || self.snap.nets.iter().any(|n| !n.1.is_empty()) }

    fn draw_live(&self, s: &Shared, g: &Gfx, c: Rect) {
        let t = self.theme();
        self.card(g, c);
        let (x, w) = (c.x + 23.0, c.w - 46.0);
        g.text(s, "Speed right now", x, c.y + 19.0, w, bold(14), t.ink, Align::Left);
        let now = match (self.counters, self.speeds.back()) { (Some(_), Some(l)) => format!("\u{2193} {}     \u{2191} {}", speed(l.0), speed(l.1)), (None, _) if self.ready() && self.snap.current.is_none() => "Not connected".into(), _ => "\u{2026}".into() };
        g.text(s, &now, x, c.y + 46.0, w, bold(15), t.ink, Align::Left);
        let (y, h) = (c.y + 74.0, 52.0);
        let top = self.speeds.iter().fold(0f64, |m, s| m.max(s.0).max(s.1));
        let max = top.max(102400.0) * 1.1;
        g.fill(rect(x, y + h, w, 1.0), 0.0, t.base);
        let n = self.speeds.len();
        let line = |k: usize| -> Vec<(f32, f32)> { self.speeds.iter().enumerate().map(|(i, v)| (x + w * (60 - n + i) as f32 / 59.0, y + h - (if k == 0 { v.0 } else { v.1 } / max) as f32 * h)).collect() };
        for (k, color) in [(0, t.down), (1, t.up)] {
            let p = line(k);
            if k == 0 && n > 1 {
                let mut a = p.clone();
                a.push((p[n - 1].0, y + h));
                a.push((p[0].0, y + h));
                let _ = g.area(s, &a, (color & 0xffffff) | 0x1a000000);
            }
            for q in p.windows(2) { g.line(q[0], q[1], 2.0, color) }
        }
        let note = if let Some(t) = self.session_text() { t } else if n > 0 { format!("Last 60 seconds, highest {}", speed(top)) } else { "Last 60 seconds".into() };
        g.text(s, &note, x, y + h + 7.0, w, text(12), t.ink2, Align::Left);
    }

    fn draw_apps(&mut self, s: &Shared, g: &Gfx, c: Rect) {
        let t = self.theme();
        self.card(g, c);
        g.text(s, "Apps", c.x + 23.0, c.y + 19.0, 60.0, bold(14), t.ink, Align::Left);
        let b = rect(c.x + c.w - 173.0, c.y + 14.0, 150.0, 28.0);
        self.zone(b, &c, Act::Field(SEARCH));
        let on = self.typing == Some(SEARCH);
        g.fill(b, 8.0, t.page);
        g.outline(b, 8.0, if on { 2.0 } else { 1.0 }, if on { t.down } else { t.line });
        g.text(s, "\u{e721}", b.x + 9.0, b.y + 8.0, 16.0, symbol(12), t.ink2, Align::Left);
        if self.search.is_empty() && !on { g.text(s, "Find an app", b.x + 28.0, b.y + 5.0, b.w - 34.0, text(13), t.ink2, Align::Left); }
        let tw = g.text(s, &self.search, b.x + 28.0, b.y + 5.0, b.w - 54.0, text(13), t.ink, Align::Left);
        if on && self.caret_on(date::now()) { g.fill(rect(b.x + 29.0 + if self.search.is_empty() { 0.0 } else { tw }, b.y + 6.0, 1.0, 16.0), 0.0, t.ink) }
        if !self.search.is_empty() {
            let r = rect(b.x + b.w - 26.0, b.y + 2.0, 24.0, 24.0);
            let hot = self.zone(r, &c, Act::ClearSearch);
            g.text(s, "\u{e711}", r.x, r.y + 7.0, r.w, symbol(10), if hot { t.ink } else { t.ink2 }, Align::Center);
        }
        let note = if !self.loaded { "Reading..." } else if self.apps.is_empty() { "No app data for this period." } else { "Click an app for details" };
        // Clear of the search box, whatever the font.
        g.text(s, note, c.x + 23.0, c.y + 52.0, c.w - 46.0, text(13), t.ink2, Align::Left);
        let r = rect(c.x + 8.0, c.y + 78.0, c.w - 14.0, c.h - 88.0);
        g.clip(r);
        let mut y = r.y - self.panels[2].scroll;
        let sum: f64 = self.apps.iter().map(|a| total(a.use_) as f64).sum();
        let top = self.apps.first().map_or(1.0, |a| total(a.use_).max(1) as f64);
        let apps = std::mem::take(&mut self.apps);
        // A search also finds the small apps that are normally summed up in one line.
        let want = self.search.trim().to_lowercase();
        let list: Vec<&App> = apps.iter().filter(|a| if want.is_empty() { total(a.use_) as f64 >= MB } else { a.name.to_lowercase().contains(&want) }).collect();
        let small = if want.is_empty() { apps.len() - list.len() } else { 0 };
        let w = r.w - 12.0;
        if list.is_empty() && !want.is_empty() && self.loaded { g.text(s, "No app matches your search.", r.x + 15.0, y + 8.0, w - 20.0, text(13), t.ink2, Align::Left); }
        for a in list {
            let row = rect(r.x, y, w, 40.0);
            if self.zone(row, &r, Act::App(a.name.clone())) { g.fill(row, 8.0, t.hover) }
            if row.y + row.h > r.y && row.y < r.y + r.h { self.app_row(s, g, a, row, top) }
            y += 40.0;
            if self.open.as_ref() == Some(&a.name) { y += self.draw_detail(s, g, a, r.x + 49.0, y, w - 59.0, sum, &r) }
        }
        if small > 0 {
            g.text(s, &format!("{} more under 1 MB each", small), r.x + 13.0, y + 8.0, w, text(13), t.ink2, Align::Left);
            y += 34.0;
        }
        self.apps = apps;
        self.row_bones(g, "apps", self.loaded, rect(r.x, r.y, w, r.h), 40.0, 12);
        g.unclip();
        let content = y + self.panels[2].scroll - r.y;
        self.finish_panel(g, 2, r, content);
    }

    /// Placeholders shaped like the rows of an app list.
    fn row_bones(&self, g: &Gfx, key: &str, ready: bool, r: Rect, step: f32, most: usize) {
        let v = self.veil(key, ready);
        if v <= 0.0 { return }
        let n = ((r.h / step) as usize).clamp(1, most);
        for i in 0..n {
            let q = rect(r.x, r.y + step * i as f32, r.w, step);
            let tw = r.w - 59.0;
            self.bones(g, Self::row_veil(v, i, n), q, self.theme().card, &[rect(q.x + 13.0, q.y + 7.0, 26.0, 26.0), rect(q.x + 49.0, q.y + 10.0, tw * [0.5, 0.36, 0.44][i % 3], 11.0), rect(q.x + 49.0 + tw - 46.0, q.y + 10.0, 46.0, 11.0), rect(q.x + 49.0, q.y + 29.0, tw * (1.0 - i as f32 / 16.0), 4.0)]);
        }
    }

    fn app_row(&self, s: &Shared, g: &Gfx, a: &App, row: Rect, top: f64) {
        let t = self.theme();
        let ic = rect(row.x + 13.0, row.y + 7.0, 26.0, 26.0);
        match &a.icon {
            Some(p) => g.icon(p, ic),
            None => {
                g.fill(ic, 6.0, t.grid);
                g.text(s, &a.name.chars().take(1).collect::<String>().to_uppercase(), ic.x, ic.y + 4.0, ic.w, text(13), t.ink, Align::Center);
            }
        }
        let (tx, tw) = (row.x + 49.0, row.w - 59.0);
        let sw = g.text(s, &sz(total(a.use_)), tx, row.y + 6.0, tw, bold(13), t.ink, Align::Right);
        let blocked = self.block_state(a).is_some_and(|b| b.0 == b.1);
        let mut nx = tx;
        if blocked { nx += 5.0 + g.text(s, "\u{e72e}", tx, row.y + 8.0, 16.0, symbol(12), BAD, Align::Left); }
        g.text(s, &if blocked { format!("{} (blocked)", a.name) } else { a.name.clone() }, nx, row.y + 6.0, tx + tw - nx - sw - 8.0, text(13), t.ink, Align::Left);
        g.fill(rect(tx, row.y + 29.0, (tw * (total(a.use_) as f64 / top) as f32).max(2.0), 4.0), 1.5, t.down);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_detail(&mut self, s: &Shared, g: &Gfx, a: &App, x: f32, y0: f32, w: f32, sum: f64, clip: &Rect) -> f32 {
        let t = self.theme();
        let mut y = y0 + 4.0;
        let state = self.block_state(a);
        if let Some((n, all)) = state {
            let label = if n == all { "Allow internet" } else { "Block internet" };
            self.button(s, g, rect(x, y, 128.0, 28.0), clip, label, Act::Block(a.name.clone(), n < all));
            y += 34.0;
        }
        let off = state.is_some_and(|b| b.0 > 0) && self.blocked.as_ref().is_some_and(|b| !b.on);
        let note = if !self.block_note.is_empty() { self.block_note.as_str() }
            else if off { "Windows Firewall is off, so blocking has no effect right now." }
            else if self.blocked.is_none() { "" }
            else if state.is_some_and(|b| b.0 > 0 && b.0 < b.1) { "Part of this app is blocked. It was probably updated since. Block it again to cover all of it." }
            else if state.is_none() { "This one can't be blocked here: it is part of Windows, a Store app, or no longer installed." } else { "" };
        if !note.is_empty() { y += g.wrap(s, note, x, y, w, text(12), t.ink2) + 8.0 }
        let line = |l: &str, v: &str, y: &mut f32| {
            let vw = g.text(s, v, x, *y, w, text(13), t.ink, Align::Right);
            g.text(s, l, x, *y, w - vw - 8.0, text(13), t.ink2, Align::Left);
            *y += 19.0;
        };
        line("Downloaded", &sz(a.use_.0), &mut y);
        line("Uploaded", &sz(a.use_.1), &mut y);
        line("Share of app data", &format!("{}%", short_num((total(a.use_) as f64 / sum * 1000.0).round() / 10.0)), &mut y);
        for (n, b) in &a.by_net { line(&format!("On {n}"), &sz(*b), &mut y) }
        if let Some(p) = &a.path { y += 4.0 + g.wrap(s, p, x, y + 4.0, w, text(11), t.ink2) }
        let days = self.detail.as_ref().filter(|d| d.0 == a.name && d.1 == self.net).map(|d| d.2.as_deref());
        let f: Font = bold(13);
        g.text(s, match days { None => "Last 7 days: reading...", Some(None) => "Last 7 days: couldn't be read", _ => "Last 7 days" }, x, y + 8.0, w, f, t.ink, Align::Left);
        y += 29.0;
        for (d, b) in days.flatten().unwrap_or_default() { line(&if *d == date::today() { "Today".into() } else { date::weekday(*d) }, &if *b == 0 { "0".into() } else { sz(*b) }, &mut y) }
        y + 10.0 - y0
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn net(d: Days) -> Vec<(String, Arc<Days>, Arc<crate::history::Hours>)> { vec![("n".into(), d.into(), Default::default())] }
    pub fn ui() -> Ui { Ui::new(Settings::load(None), true, std::sync::mpsc::channel().0, Default::default()) }

    #[test]
    fn sizes() {
        assert_eq!([size(0.0), size(1.0), size(1.5 * MB), size(83.72 * GB), size(111.4 * GB)], ["0 KB", "1 KB", "2 MB", "83.7 GB", "111 GB"]);
        assert_eq!([nice_max(11.3 * GB), nice_max(3.0 * MB)], [20.0 * GB, 4.0 * MB]);
        assert_eq!([short_num(100.0), short_num(2.5)], ["100", "2.5"]);
    }

    #[test]
    fn limit_form_checks_input() {
        let mut u = ui();
        u.run(Act::Limit);
        for (gb, day, ok) in [("", "5", true), ("0", "5", false), (".", "5", false), ("50", "29", false), ("50", "", false), ("50", "28", true)] {
            u.limit_open = true;
            u.fields = [gb.into(), day.into()];
            u.run(Act::Save);
            assert_eq!(!u.limit_open, ok, "{gb} / {day}");
        }
        assert_eq!((u.settings.limit(""), u.settings.cycle_day()), (50.0, 28));
    }

    /// Pictures of every page with the Linux drawing: `RUSTFLAGS="--cfg soft" SHOTS=<folder> cargo test soft`
    #[cfg(soft)]
    #[test]
    fn soft_pictures() {
        let dir = std::path::PathBuf::from(std::env::var("SHOTS").expect("SHOTS is the folder for the pictures"));
        let (out, msgs) = std::sync::mpsc::channel();
        let (cmds, inbox) = std::sync::mpsc::channel();
        let latest: Arc<AtomicU32> = Default::default();
        let seen = latest.clone();
        std::thread::spawn(move || crate::data::Worker::new(crate::data::Post { out, window: 0 }, seen, true, None, vec![]).run(inbox));
        let mut u = Ui::new(Settings::load(None), true, cmds, latest);
        let _ = u.settings.set("limit:", Some("120".into()));
        u.demo_speeds();
        u.load(false);
        let wait = |u: &mut Ui| while let Ok(m) = msgs.recv_timeout(std::time::Duration::from_millis(400)) { u.receive(m) };
        wait(&mut u);
        let s = Shared::new(None);
        for (name, act, scale) in [("main", None, 1.0), ("detail", Some(Act::App(u.apps[1].name.clone())), 1.25), ("insights", Some(Act::Page(Page::Insights)), 1.0), ("settings", Some(Act::Page(Page::Settings)), 1.0)] {
            if let Some(a) = act { u.run(a); }
            wait(&mut u);
            if name == "insights" { u.receive(Msg::Update(News::Ready("9.0.0".into()))) }
            (u.grow, u.dark) = (1.0, name != "settings");
            u.mouse = if name == "detail" { (560.0, 420.0) } else { (-1.0, -1.0) };
            let g = Gfx::new((1220.0 * scale) as u32, (800.0 * scale) as u32, scale).unwrap();
            let t = std::time::Instant::now();
            u.draw(&s, &g, 1220.0, 800.0);
            let first = t.elapsed();
            for _ in 0..10 { u.draw(&s, &g, 1220.0, 800.0) }
            println!("{name}: first {first:?}, then {:?}", (t.elapsed() - first) / 10);
            g.save(&dir.join(format!("{name}.png"))).unwrap();
        }
    }

    #[cfg(all(windows, not(soft)))]
    #[test]
    fn draws_at_any_size() {
        use windows::Win32::Graphics::Imaging::*;
        use windows::Win32::System::Com::*;
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
            let s = Shared::new().unwrap();
            for (w, h) in [(1, 1), (64, 64), (300, 200), (1020, 600), (3840, 2160)] {
                let g = s.image(&f.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).unwrap()).unwrap();
                let mut u = ui();
                u.snap.nets = net(Days::from([(date::today(), (5, 7))]));
                u.mouse = (w as f32 / 2.0, h as f32 / 2.0);
                for act in [Act::Table, Act::Limit, Act::Table, Act::Page(Page::Insights), Act::Page(Page::Settings), Act::Page(Page::Overview), Act::Period(Period::Today), Act::Period(Period::Last), Act::Period(Period::All), Act::Period(Period::Cycle)] {
                    u.run(act);
                    g.rt.BeginDraw();
                    u.draw(&s, &g, w as f32, h as f32);
                    u.draw_speed(&s, &g);
                    u.draw_mini(&s, &g, w as f32, h as f32);
                    g.rt.EndDraw(None, None).unwrap();
                }
            }
        }
    }

    #[test]
    fn alerts_once_per_level() {
        let mut u = ui();
        u.settings.set("limit:", Some("10".into())).unwrap();
        let at = |u: &mut Ui, gb: f64| { u.snap.nets = net(Days::from([(date::today(), ((gb * GB) as u64, 0))])); u.alerts().len() };
        assert_eq!([7.0, 8.5, 8.6, 10.5, 11.0].map(|g| at(&mut u, g)), [0, 1, 0, 1, 0]);
        let start = u.cycle_start();
        u.settings.set("alert:", Some(format!("{}:100", start - 31))).unwrap(); // from last month
        assert_eq!(at(&mut u, 11.0), 1);
        u.settings.set("alerts", Some("0".into())).unwrap();
        u.settings.set("alert:", None).unwrap();
        assert_eq!(at(&mut u, 11.0), 0);
    }

    #[test]
    fn auto_refresh_waits_its_turn() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut u = Ui::new(Settings::load(None), true, tx, Default::default());
        u.load(false);
        u.auto();
        assert_eq!(rx.try_iter().count(), 1);
        u.receive(Msg::Idle(1, true));
        u.receive(Msg::Snapshot(Snapshot { nets: net(Days::new()), ..Default::default() }));
        assert!(!u.ready()); // a network without any numbers yet
        u.auto();
        u.auto();
        assert_eq!(rx.try_iter().count(), 1);
        u.run(Act::Period(Period::All)); // before any history has arrived
        assert!(matches!(rx.try_recv(), Ok(Cmd::Load { from: 0, .. })));
    }

    #[test]
    fn search_takes_text_and_leaves_the_limit_alone() {
        let mut u = ui();
        u.run(Act::Field(SEARCH));
        for c in "Br\t\u{6}av".chars() { u.typed(c) }
        u.typed('\u{8}');
        u.enter();
        assert_eq!((u.search.as_str(), u.settings.limits().len()), ("Bra", 0));
    }

    #[test]
    fn export_is_safe_and_complete() {
        assert_eq!([cell("a,\"b\""), cell("=1+1"), cell("Plain app")], ["\"a,\"\"b\"\"\"", "'=1+1", "Plain app"]);
        let mut u = ui();
        u.period = Period::Week;
        u.net = "a/b:c".into();
        u.snap.nets = vec![("a/b:c".into(), Days::from([(date::today(), (3 << 20, 1 << 20))]).into(), Default::default())];
        let (name, t) = u.csv();
        assert_eq!(t.lines().count(), 8);
        assert!(t.contains(&format!("Day,{},3.00,1.00,4.00", date::iso(date::today()))));
        assert!(!name.contains(['/', ':']));
    }

    #[test]
    fn the_text_cursor_blinks() {
        let mut u = ui();
        u.run(Act::Field(SEARCH));
        let at = |u: &Ui, ms: i64| u.caret_on(u.caret + ms * 10_000);
        assert!(!at(&u, 0)); // another window has the keyboard
        u.active = true;
        assert_eq!([0, 500, 540, 1050, 1070].map(|ms| at(&u, ms)), [true, true, false, false, true]);
        u.caret -= 6_000_000;
        assert!(!u.caret_on(date::now()));
        u.typed('a');
        assert!(u.caret_on(date::now())); // typing keeps it on
        u.blink = u32::MAX;
        assert!(at(&u, 540));
    }

    #[test]
    fn hovering_redraws_only_for_another_bar() {
        let mut u = ui();
        u.chart = rect(100.0, 0.0, 300.0, 50.0);
        u.grid = (rect(100.0, 0.0, 300.0, 100.0), 30, 1);
        assert_eq!(u.cell((101.0, 5.0)), u.cell((109.0, 40.0)));
        assert_ne!(u.cell((101.0, 5.0)), u.cell((111.0, 5.0)));
        assert_eq!(u.cell((101.0, 60.0)), None); // scrolled out of view
    }

    #[test]
    fn progress_is_shown_as_it_is() {
        let mut u = ui();
        u.load(true);
        assert!(u.job.as_ref().is_some_and(|j| j.total == 0)); // waiting: nothing claimed yet
        u.receive(Msg::Progress(2, 5));
        assert!(u.job.as_ref().is_some_and(|j| (j.done, j.total, j.ended) == (2, 5, 0)));
        let id = u.latest.load(Ordering::Relaxed);
        u.receive(Msg::Idle(id, false));
        assert!(u.job.as_ref().is_some_and(|j| j.ended > 0 && !j.ok));
        assert!(u.second());
        u.job.as_mut().unwrap().ended -= 20_000_000;
        assert!(u.second() && u.job.is_none() && !u.second());
        u.auto(); // the automatic one stays quiet
        assert!(u.job.is_none());
    }

    #[test]
    fn someone_who_left_is_told_once_everything_is_read() {
        let mut u = ui();
        u.load(true);
        u.left = true;
        u.receive(Msg::Older(3, 9));
        assert!(u.left_note().is_none());
        u.receive(Msg::Idle(u.latest.load(Ordering::Relaxed), true));
        assert!(u.left_note().is_none() && u.long_wait()); // older history is still being read
        u.receive(Msg::Older(0, 0));
        assert!(u.left_note().is_some() && u.left_note().is_none());
    }

    #[test]
    fn keyboard_stays_on_the_same_control() {
        let mut u = ui();
        let z = |act: Act| Zone { r: Rect::default(), act };
        u.zones = vec![z(Act::Refresh), z(Act::Page(Page::Settings))];
        u.tab(false);
        u.tab(false);
        assert_eq!(u.focus, Some(Act::Page(Page::Settings)));
        u.zones = vec![z(Act::Folder), z(Act::Page(Page::Settings)), z(Act::Refresh)]; // the page changed
        u.tab(false);
        assert_eq!(u.focus, Some(Act::Refresh));
    }

    #[test]
    fn details_belong_to_one_network() {
        let mut u = ui();
        u.open = Some("A".into());
        u.receive(Msg::Detail("A".into(), String::new(), Some(vec![])));
        assert!(u.detail_ready());
        u.run(Act::Net("other".into()));
        assert!(!u.detail_ready()); // the old network's numbers are not shown
    }

    #[test]
    fn export_waits_for_the_apps() {
        let mut u = ui();
        u.load(false);
        assert!(matches!(u.run(Act::Export), Ask::Nothing) && !u.export_due());
        u.receive(Msg::Apps(1, vec![]));
        assert!(u.export_due() && !u.export_due() && matches!(u.run(Act::Export), Ask::Export));
    }

    #[cfg(windows)]
    #[test]
    fn blocking_covers_every_version_but_not_windows() {
        let mut u = ui();
        u.apps = vec![App { name: "A".into(), path: None, exes: ["C:\\A\\1\\a.exe", "C:\\A\\2\\a.exe", "C:\\Windows\\a.exe"].map(String::from).into(), icon: None, ids: Default::default(), use_: (1, 1), by_net: vec![] }];
        assert!(u.block_state(&u.apps[0]).is_none()); // the firewall hasn't been read yet
        u.receive(Msg::Blocked(Some(Blocked { paths: ["c:\\a\\1\\a.exe".to_string()].into(), on: true }), String::new()));
        assert_eq!(u.block_state(&u.apps[0]), Some((1, 2)));
        assert!(matches!(u.run(Act::Block("A".into(), true)), Ask::Block(true, p) if p.len() == 2));
    }

    #[test]
    fn an_update_is_told_once() {
        let mut u = ui();
        u.receive(Msg::Update(News::Loading("99.0.0".into())));
        assert!(u.update_due().is_none() && u.update_button().is_none());
        u.receive(Msg::Update(News::Ready("99.0.0".into())));
        assert!(u.update_due().is_some() && u.update_due().is_none());
        // Offline later on, the downloaded version can still be installed.
        u.receive(Msg::Update(News::Unreachable));
        assert_eq!(u.update_button().unwrap().1, Act::Restart);
        assert!(matches!(u.run(Act::Restart), Ask::Restart) && matches!(u.run(Act::Restart), Ask::Nothing) && u.update_button().is_none());
        u.receive(Msg::Update(News::Undone("no".into())));
        assert!(u.update_button().is_some() && !u.restart);
        u.receive(Msg::Update(News::Installed));
        assert!(u.restart);
        u.receive(Msg::Update(News::ByHand("99.0.1".into())));
        assert_eq!(u.update_button().unwrap().1, Act::GetUpdate);
        u.receive(Msg::Update(News::Latest));
        assert!(u.update_button().is_none());
    }

    #[test]
    fn periods_cover_the_right_days() {
        let mut u = ui();
        let t = date::today();
        u.snap.nets = net(Days::from([(t - 200, (GB as u64, 0)), (t, (GB as u64, 0))]));
        u.settings.set("cycleDay", Some("1".into())).unwrap();
        u.period = Period::Last;
        let (a, b) = u.range();
        let (y, m, _) = date::civil(t);
        assert_eq!((b + 1, date::add_month(a, 1)), (date::from_civil(y, m, 1), b + 1));
        u.period = Period::All;
        assert_eq!((u.range(), u.by_month()), ((t - 200, t), true));
        assert_eq!(u.buckets().iter().map(|x| total(x.b)).sum::<u64>(), 2 * GB as u64);
        u.run(Act::Net("n".into()));
        assert_eq!(u.net, "n");
        u.run(Act::Net("n".into())); // again: back to all
        assert_eq!(u.net, "");
    }

    #[test]
    fn limit_warns() {
        let mut u = ui();
        u.settings.set("limit:", Some("10".into())).unwrap();
        for (gb, mark) in [(7.0, "\u{2713}"), (8.5, "\u{26a0} Close"), (10.5, "\u{26a0} Over")] {
            u.snap.nets = net(Days::from([(date::today(), ((gb * GB) as u64, 0))]));
            assert!(u.limit_text().1.starts_with(mark), "{}", u.limit_text().1);
        }
    }
}
