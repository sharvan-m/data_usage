//! What the window shows and how it reacts. Everything is laid out again on each draw.
use crate::data::{total, App, Bytes, Cmd, Days, Msg, Snapshot};
use crate::date;
use crate::gfx::{bold, rect, symbol, text, title, Align, Font, Gfx, Rect, Shared};
use crate::settings::Settings;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

const GB: f64 = 1073741824.0;
const MB: f64 = 1048576.0;
const SIDE: f32 = 248.0;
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
pub enum Period { Today, Week, Month, Cycle }

#[derive(Clone, PartialEq, Debug)]
pub enum Act { Period(Period), Net(String), Table, Limit, Field(usize), Save, App(String), Refresh, WinSettings, Min, Max, Close }

/// Things only the window itself can do.
pub enum Ask { Nothing, WinSettings, Min, Max, Close }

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
    pub focus: Option<usize>,
    hours: HashMap<String, Vec<Bytes>>,
    status: String,
    table: bool,
    limit_open: bool,
    typing: Option<usize>,
    open: Option<String>,
    detail: Option<(String, Vec<(i64, u64)>)>,
    speeds: VecDeque<(f64, f64)>,
    counters: Option<(u64, u64, i64)>,
    pub mouse: (f32, f32),
    zones: Vec<Zone>,
    panels: [Panel; 3], // networks, main column, apps
    chart: Rect,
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

fn sum(days: &Days, from: i64, to: i64) -> Bytes { days.range(from..=to.max(from)).fold((0, 0), |a, (_, b)| (a.0 + b.0, a.1 + b.1)) }

struct Bucket { label: String, tip: String, b: Bytes }

impl Ui {
    pub fn new(settings: Settings, dark: bool, cmds: Sender<Cmd>, latest: Arc<AtomicU32>) -> Self {
        Self {
            settings, dark, maximized: false, period: Period::Month, net: String::new(), snap: Default::default(), apps: vec![], loaded: false, grow: 1.0, logo: None,
            fields: Default::default(), help: String::new(), focus: None, hours: Default::default(), status: "Reading from Windows...".into(), table: false, limit_open: false, typing: None,
            open: None, detail: None, speeds: Default::default(), counters: None, mouse: (-1.0, -1.0), zones: vec![], panels: Default::default(), chart: Rect::default(), live: Default::default(), drag: None, cmds, latest,
        }
    }

    fn theme(&self) -> &'static Theme { if self.dark { &DARK } else { &LIGHT } }

    fn cycle_start(&self) -> i64 {
        let t = date::today();
        let (y, m, _) = date::civil(t);
        let s = date::from_civil(y, m, self.settings.cycle_day());
        if s > t { date::add_month(s, -1) } else { s }
    }

    fn from(&self) -> i64 {
        let t = date::today();
        match self.period { Period::Today => t, Period::Week => t - 6, Period::Month => t - 29, Period::Cycle => self.cycle_start() }
    }

    fn sum(&self, net: &str, from: i64, to: i64) -> Bytes {
        self.snap.nets.iter().filter(|n| net.is_empty() || n.0 == net).fold((0, 0), |a, n| { let b = sum(&n.1, from, to); (a.0 + b.0, a.1 + b.1) })
    }

    pub fn load(&mut self, refresh: bool) {
        let id = self.latest.fetch_add(1, Ordering::Relaxed) + 1;
        if !refresh { self.grow = 0.0; self.loaded = false; self.apps.clear() }
        let _ = self.cmds.send(Cmd::Load { id, from: self.from(), net: self.net.clone(), refresh });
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
            Msg::Hours(h) => self.hours = h,
            Msg::Apps(id, a) => if id == self.latest.load(Ordering::Relaxed) { self.apps = a; self.loaded = true; self.ask_detail() },
            Msg::Detail(app, d) => self.detail = Some((app, d)),
            Msg::Known(found) => {
                for n in self.settings.networks() { if !found.contains(&n) { let _ = self.settings.set(&format!("net:{n}"), None); } }
                let new = found.iter().any(|n| !self.snap.nets.iter().any(|x| x.0 == *n));
                for n in found { let _ = self.settings.set(&format!("net:{n}"), Some("1".into())); }
                if new { self.load(true) }
            }
        }
    }

    /// Called every second with the adapter's byte counters.
    pub fn tick(&mut self, now: Option<(u64, u64)>) {
        let Some((d, u)) = now else { self.counters = None; return };
        let t = date::now();
        if let Some((d0, u0, t0)) = self.counters {
            let s = ((t - t0) as f64 / 1e7).max(0.2);
            self.speeds.push_back((d.saturating_sub(d0) as f64 / s, u.saturating_sub(u0) as f64 / s));
            if self.speeds.len() > 60 { self.speeds.pop_front(); }
        }
        self.counters = Some((d, u, t));
    }

    pub fn demo_speeds(&mut self) {
        for i in 0..60 { let x = i as f64; self.speeds.push_back((MB * (2.4 + 1.5 * (x / 6.0).sin() + (x / 2.3).cos() * 0.5), MB * (0.5 + 0.3 * (x / 4.0).cos()))) }
        self.counters = Some((0, 0, date::now()));
    }

    // ---- input ----

    pub fn hit(&self, p: (f32, f32)) -> Option<usize> { self.zones.iter().rposition(|z| z.r.has(p)) }
    pub fn detail_ready(&self) -> bool { self.detail.as_ref().map(|d| &d.0) == self.open.as_ref() }
    pub fn in_chart(&self, p: (f32, f32)) -> bool { !self.table && self.chart.has(p) }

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
        let i = match self.focus { None => if back { n - 1 } else { 0 }, Some(i) => if back { (i + n - 1) % n } else { (i + 1) % n } };
        self.focus = Some(i);
        self.typing = if let Act::Field(f) = self.zones[i].act { Some(f) } else { None };
    }

    pub fn enter(&mut self) -> Ask {
        if self.typing.is_some() { return self.run(Act::Save) }
        match self.focus.and_then(|i| self.zones.get(i)).map(|z| z.act.clone()) { Some(a) => self.run(a), None => Ask::Nothing }
    }

    pub fn typed(&mut self, c: char) {
        let Some(f) = self.typing else { return };
        if c == '\u{8}' { self.fields[f].pop(); }
        else if (c.is_ascii_digit() || (c == '.' && f == 0)) && self.fields[f].len() < 7 { self.fields[f].push(c) }
    }

    pub fn run(&mut self, a: Act) -> Ask {
        if !matches!(a, Act::Field(_)) { self.typing = None }
        match a {
            Act::Period(p) => { self.period = p; self.panels[2].scroll = 0.0; self.load(false) }
            Act::Net(n) => { self.net = n; self.limit_open = false; self.panels[2].scroll = 0.0; self.load(false) }
            Act::Table => self.table = !self.table,
            Act::Limit => {
                self.limit_open = !self.limit_open;
                let l = self.settings.limit(&self.net);
                self.fields = [if l > 0.0 { short_num(l) } else { String::new() }, self.settings.cycle_day().to_string()];
                self.help = format!("Saved for {}. Leave the limit empty to remove it. This only warns you here; it doesn't stop your internet.", self.who());
                if self.limit_open { self.typing = Some(0) }
            }
            Act::Field(f) => self.typing = Some(f),
            Act::Save => self.save(),
            Act::App(n) => { self.open = if self.open.as_ref() == Some(&n) { None } else { Some(n) }; self.ask_detail() }
            Act::Refresh => self.load(true),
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
        self.limit_open = false;
        if self.period == Period::Cycle { self.load(false) }
    }

    fn who(&self) -> &str { if self.net.is_empty() { "all networks together" } else { &self.net } }

    pub fn limit_text(&self) -> (f64, String) {
        let lim = self.settings.limit(&self.net);
        if lim <= 0.0 { return (-1.0, format!("No limit set for {}.", self.who())) }
        let from = self.cycle_start();
        let used = total(self.sum(&self.net, from, date::today()));
        let share = used as f64 / (lim * GB);
        let state = if share >= 1.0 { "\u{26a0} Over the limit: " } else if share >= 0.8 { "\u{26a0} Close to the limit: " } else { "\u{2713} " };
        (share, format!("{state}{} of {} GB used ({:.0}%) for {} since {}. Resets {}.", sz(used), short_num(lim), share * 100.0, self.who(), date::short(from), date::short(date::add_month(from, 1))))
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
        let main = act == Act::Save;
        let hot = self.zone(r, clip, act);
        if main { g.fill(r, 8.0, ACCENT) } else if hot { g.fill(r, 8.0, t.hover) }
        if !main { g.outline(r, 8.0, 1.0, t.line) }
        g.text(s, label, r.x, r.y + (r.h - 17.5) / 2.0, r.w, text(13), if main { WHITE } else { t.ink }, Align::Center);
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
        g.fill(all, 0.0, t.page);
        let from = self.from();
        self.draw_side(s, g, h, from);

        let x = SIDE + 24.0;
        let right = w - 24.0;
        // period switch
        let widths = [66.0, 66.0, 74.0, 87.0];
        let sw = widths.iter().sum::<f32>() + 6.0;
        let sr = rect(right - sw, 46.0, sw, 37.0);
        g.fill(sr, 11.0, t.card);
        g.outline(sr, 11.0, 1.0, t.line);
        let mut px = sr.x + 3.0;
        for ((p, name), pw) in [(Period::Today, "Today"), (Period::Week, "7 days"), (Period::Month, "30 days"), (Period::Cycle, "This cycle")].into_iter().zip(widths) {
            let r = rect(px, sr.y + 3.0, pw, 31.0);
            let hot = self.zone(r, &all, Act::Period(p));
            let on = self.period == p;
            if on { g.fill(r, 8.0, ACCENT) }
            g.text(s, name, r.x, r.y + 7.0, r.w, text(13), if on { WHITE } else if hot { t.ink } else { t.ink2 }, Align::Center);
            px += pw;
        }
        let head = if self.net.is_empty() { "All networks".to_string() } else { self.net.clone() };
        g.text(s, &head, x, 41.0, sr.x - x - 16.0, title(24), t.ink, Align::Left);
        let span = if self.period == Period::Today { "Today so far".into() } else { format!("{} to today", date::long(from)) };
        g.text(s, &span, x, 73.0, sr.x - x - 16.0, text(13), t.ink2, Align::Left);

        let (top, room) = (108.0, h - 108.0 - 22.0);
        let lw = ((right - x - 16.0) * 17.0 / 27.0).floor();
        self.draw_main(s, g, rect(x, top, lw, room), from);
        self.draw_apps(s, g, rect(x + lw + 16.0, top, right - x - lw - 16.0, room));

        for (i, (a, icon)) in [(Act::Min, "\u{e921}"), (Act::Max, if self.maximized { "\u{e923}" } else { "\u{e922}" }), (Act::Close, "\u{e8bb}")].into_iter().enumerate() {
            let r = rect(w - 46.0 * (3 - i) as f32, 0.0, 46.0, 34.0);
            let hot = self.zone(r, &all, a);
            if hot { g.fill(r, 0.0, if i == 2 { BAD } else { t.hover }) }
            g.text(s, icon, r.x, 12.0, r.w, symbol(10), if hot && i == 2 { WHITE } else if hot { t.ink } else { t.ink2 }, Align::Center);
        }
        if let Some(z) = self.focus.and_then(|i| self.zones.get(i)) { g.outline(rect(z.r.x - 1.0, z.r.y - 1.0, z.r.w + 2.0, z.r.h + 2.0), 9.0, 2.0, t.down) }
    }

    fn draw_side(&mut self, s: &Shared, g: &Gfx, h: f32, from: i64) {
        let t = self.theme();
        g.fill(rect(0.0, 0.0, SIDE, h), 0.0, t.side);
        g.fill(rect(SIDE - 1.0, 0.0, 1.0, h), 0.0, t.line);
        if let Some(l) = &self.logo { g.icon(l, rect(22.0, 18.0, 32.0, 32.0)) }
        g.text(s, "Data Usage", 65.0, 23.0, 170.0, bold(16), t.ink, Align::Left);
        g.text(s, "Networks", 24.0, 76.0, 200.0, text(12), t.ink2, Align::Left);
        let side = rect(0.0, 0.0, SIDE, h);
        g.text(s, concat!("Version ", env!("CARGO_PKG_VERSION")), 24.0, h - 28.0, 200.0, text(12), t.ink2, Align::Left);
        self.button(s, g, rect(14.0, h - 66.0, 219.0, 30.0), &side, "Windows data settings", Act::WinSettings);
        self.button(s, g, rect(14.0, h - 102.0, 219.0, 30.0), &side, "Refresh", Act::Refresh);
        let sh = s.wrapped_height(&self.status, text(12), 205.0);
        g.wrap(s, &self.status, 24.0, h - 112.0 - sh, 205.0, text(12), t.ink2);

        let r = rect(14.0, 97.0, 226.0, (h - 126.0 - sh - 97.0).max(40.0));
        let mut rows = vec![(String::new(), total(self.sum("", from, i64::MAX)))];
        let mut nets: Vec<(String, u64)> = self.snap.nets.iter().map(|n| (n.0.clone(), total(sum(&n.1, from, i64::MAX)))).filter(|n| n.1 > 0 || n.0 == self.net || Some(&n.0) == self.snap.current.as_ref()).collect();
        nets.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        rows.extend(nets);
        g.clip(r);
        let mut y = r.y - self.panels[0].scroll;
        for (n, b) in rows {
            let live = !n.is_empty() && Some(&n) == self.snap.current.as_ref();
            let row = rect(r.x, y, 219.0, if live { 51.0 } else { 35.0 });
            let mid = row.y + row.h / 2.0;
            let hot = self.zone(row, &r, Act::Net(n.clone()));
            if n == self.net { g.fill(row, 9.0, t.sel) } else if hot { g.fill(row, 9.0, t.hover) }
            g.text(s, if n.is_empty() { "\u{e774}" } else { "\u{e701}" }, row.x + 10.0, mid - 7.5, 20.0, symbol(15), t.ink2, Align::Left);
            let amount = if self.ready() { sz(b) } else { String::new() };
            let aw = g.text(s, &amount, row.x + 120.0, mid - 9.0, 89.0, text(13), t.ink2, Align::Right);
            let name = if n.is_empty() { "All networks" } else { &n };
            g.text(s, name, row.x + 36.0, if live { row.y + 9.0 } else { mid - 9.0 }, 165.0 - aw, text(13), t.ink, Align::Left);
            if live {
                g.fill(rect(row.x + 36.0, row.y + 32.0, 6.0, 6.0), 3.0, GOOD);
                g.text(s, "Connected", row.x + 47.0, row.y + 27.0, 100.0, text(11), t.ink2, Align::Left);
            }
            y += row.h + 2.0;
        }
        g.unclip();
        let content = y + self.panels[0].scroll - r.y;
        self.finish_panel(g, 0, r, content);
    }

    fn buckets(&self, from: i64) -> Vec<Bucket> {
        let mine = |n: &str| self.net.is_empty() || n == self.net;
        if self.period == Period::Today {
            return (0..24).map(|h| Bucket {
                label: date::hour_name(h),
                tip: format!("{} to {}", date::hour_name(h), date::hour_name(h + 1)),
                b: self.hours.iter().filter(|x| mine(x.0)).filter_map(|x| x.1.get(h)).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1)),
            }).collect();
        }
        (from..=date::today()).map(|d| Bucket { label: date::short(d), tip: date::weekday(d), b: self.sum(&self.net, d, d) }).collect()
    }

    fn compare(&self, from: i64, now: u64) -> String {
        let len = date::today() - from + 1;
        let before = total(self.sum(&self.net, from - len, from - 1));
        if self.period == Period::Today { return format!("Yesterday, full day: {}", sz(before)) }
        if self.period == Period::Cycle || before == 0 { return String::new() }
        let c = (now as f64 - before as f64) * 100.0 / before as f64;
        let span = format!("the {len} days before ({})", sz(before));
        if c.abs() < 1.0 { format!("About the same as {span}") } else { format!("{:.0}% {} than {span}", c.abs(), if c > 0.0 { "more" } else { "less" }) }
    }

    fn draw_main(&mut self, s: &Shared, g: &Gfx, r: Rect, from: i64) {
        let t = self.theme();
        let view = rect(r.x, r.y, r.w + 14.0, r.h);
        g.clip(view);
        let y0 = r.y - self.panels[1].scroll;
        let buckets = self.buckets(from);
        let used = self.sum(&self.net, from, i64::MAX);
        let ready = self.ready();
        let shown: Vec<&Bucket> = buckets.iter().rev().filter(|b| total(b.b) > 0).collect();
        let plot = if self.table { 24.0 * (shown.len() + 1) as f32 } else { 210.0 };
        let c = rect(r.x, y0, r.w, 172.0 + plot + 18.0);
        self.card(g, c);
        let (x, iw) = (c.x + 23.0, c.w - 46.0);
        g.text(s, &if ready { sz(total(used)) } else { "\u{2026}".into() }, x, c.y + 11.0, iw - 120.0, title(46), t.ink, Align::Left);
        if ready { g.text(s, &self.compare(from, total(used)), x, c.y + 72.0, iw, text(13), t.ink2, Align::Left); }
        self.button(s, g, rect(c.x + c.w - 128.0, c.y + 19.0, 106.0, 30.0), &view, if self.table { "Show as graph" } else { "Show as table" }, Act::Table);
        let today = self.period == Period::Today;
        let n = if today { date::hour() + 1 } else { buckets.len() };
        let peak = buckets.iter().max_by_key(|b| total(b.b)).filter(|b| total(b.b) > 0);
        let stats = [
            ("Downloaded", sz(used.0), Some(t.down)), ("Uploaded", sz(used.1), Some(t.up)),
            (if today { "Hourly average" } else { "Daily average" }, size(total(used) as f64 / n as f64), None),
            (if today { "Busiest hour" } else { "Busiest day" }, peak.map_or("None".into(), |b| b.label.clone()), None),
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
            cols(g, area.y, [if today { "Hour" } else { "Day" }, "Total", "Downloaded", "Uploaded"], t.ink2);
            for (i, b) in shown.iter().enumerate() { cols(g, area.y + 24.0 * (i + 1) as f32, [&b.tip, &sz(total(b.b)), &sz(b.b.0), &sz(b.b.1)], t.ink) }
        } else {
            self.chart = rect(area.x + 52.0, area.y, area.w - 52.0, area.h).cut(&view);
            self.draw_chart(s, g, area, &buckets);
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
            let lines = [(b.tip.clone(), t.ink), (sz(total(b.b)) + " total", t.ink), (sz(b.b.0) + " downloaded", t.ink2), (sz(b.b.1) + " uploaded", t.ink2)];
            let (tw, th) = (136.0, 76.0);
            let mut tx = x0 + band * (i + 1) as f32 + 6.0;
            if tx + tw > a.x + a.w { tx = x0 + band * i as f32 - tw - 6.0 }
            let r = rect(tx, a.y + 2.0, tw, th);
            g.fill(r, 6.0, t.card);
            g.outline(r, 6.0, 1.0, t.base);
            for (k, (l, c)) in lines.iter().enumerate() { g.text(s, l, r.x + 10.0, r.y + 6.0 + 16.0 * k as f32, tw - 16.0, text(12), *c, Align::Left); }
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
            g.fill(rect(x, y + 2.0, w, 8.0), 4.0, t.grid);
            let k = if share >= 1.0 { BAD } else if share >= 0.8 { WARN } else { GOOD };
            if share > 0.0 { g.fill(rect(x, y + 2.0, (w * share.min(1.0) as f32).max(8.0), 8.0), 4.0, k) }
            y += 20.0;
        }
        g.wrap(s, note, x, y, w, text(13), t.ink2);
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
            if on { g.fill(rect(b.x + 8.0 + tw, b.y + 6.0, 1.0, 15.0), 0.0, t.ink) }
            g.text(s, unit, b.x + 72.0, y + 5.0, 24.0, text(13), t.ink, Align::Left);
            y += 35.0;
        }
        self.button(s, g, rect(x, y, w, 32.0), view, "Save limit", Act::Save);
        g.wrap(s, &self.help, x, y + 40.0, w, text(12), t.ink2);
    }

    /// Redraws only the speed card, once a second.
    pub fn draw_speed(&self, s: &Shared, g: &Gfx) {
        g.clip(self.live.0.cut(&self.live.1));
        g.fill(self.live.0, 0.0, self.theme().page);
        self.draw_live(s, g, self.live.0);
        g.unclip();
    }

    pub fn ready(&self) -> bool { !self.snap.nets.is_empty() }

    fn draw_live(&self, s: &Shared, g: &Gfx, c: Rect) {
        let t = self.theme();
        self.card(g, c);
        let (x, w) = (c.x + 23.0, c.w - 46.0);
        g.text(s, "Speed right now", x, c.y + 19.0, w, bold(14), t.ink, Align::Left);
        let now = match (self.counters, self.speeds.back()) { (Some(_), Some(l)) => format!("\u{2193} {}     \u{2191} {}", speed(l.0), speed(l.1)), (None, _) if self.ready() => "Not connected".into(), _ => "\u{2026}".into() };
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
        let note = if n > 0 { format!("Last 60 seconds, highest {}", speed(top)) } else { "Last 60 seconds".into() };
        g.text(s, &note, x, y + h + 7.0, w, text(12), t.ink2, Align::Left);
    }

    fn draw_apps(&mut self, s: &Shared, g: &Gfx, c: Rect) {
        let t = self.theme();
        self.card(g, c);
        g.text(s, "Apps", c.x + 23.0, c.y + 19.0, 200.0, bold(14), t.ink, Align::Left);
        let note = if !self.loaded { "Reading..." } else if self.apps.is_empty() { "No app data for this period." } else { "Click an app for details" };
        g.text(s, note, c.x + 23.0, c.y + 38.0, c.w - 46.0, text(13), t.ink2, Align::Left);
        let r = rect(c.x + 8.0, c.y + 62.0, c.w - 14.0, c.h - 72.0);
        g.clip(r);
        let mut y = r.y - self.panels[2].scroll;
        let sum: f64 = self.apps.iter().map(|a| total(a.use_) as f64).sum();
        let top = self.apps.first().map_or(1.0, |a| total(a.use_).max(1) as f64);
        let apps = std::mem::take(&mut self.apps);
        let big = apps.iter().take_while(|a| total(a.use_) as f64 >= MB).count();
        let w = r.w - 12.0;
        for a in &apps[..big] {
            let row = rect(r.x, y, w, 40.0);
            if self.zone(row, &r, Act::App(a.name.clone())) { g.fill(row, 8.0, t.hover) }
            if row.y + row.h > r.y && row.y < r.y + r.h {
                let ic = rect(row.x + 13.0, row.y + 7.0, 26.0, 26.0);
                match &a.icon {
                    Some(p) => g.icon(p, ic),
                    None => {
                        g.fill(ic, 6.0, t.grid);
                        g.text(s, &a.name.chars().take(1).collect::<String>().to_uppercase(), ic.x, ic.y + 4.0, ic.w, text(13), t.ink, Align::Center);
                    }
                }
                let tx = row.x + 49.0;
                let tw = w - 59.0;
                let sw = g.text(s, &sz(total(a.use_)), tx, row.y + 6.0, tw, bold(13), t.ink, Align::Right);
                g.text(s, &a.name, tx, row.y + 6.0, tw - sw - 8.0, text(13), t.ink, Align::Left);
                g.fill(rect(tx, row.y + 29.0, (tw * (total(a.use_) as f64 / top) as f32).max(2.0), 4.0), 1.5, t.down);
            }
            y += 40.0;
            if self.open.as_ref() == Some(&a.name) { y += self.draw_detail(s, g, a, r.x + 49.0, y, w - 59.0, sum) }
        }
        if apps.len() > big {
            g.text(s, &format!("{} more under 1 MB each", apps.len() - big), r.x + 13.0, y + 8.0, w, text(13), t.ink2, Align::Left);
            y += 34.0;
        }
        self.apps = apps;
        g.unclip();
        let content = y + self.panels[2].scroll - r.y;
        self.finish_panel(g, 2, r, content);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_detail(&self, s: &Shared, g: &Gfx, a: &App, x: f32, y0: f32, w: f32, sum: f64) -> f32 {
        let t = self.theme();
        let mut y = y0 + 2.0;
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
        let days = self.detail.as_ref().filter(|d| d.0 == a.name);
        let f: Font = bold(13);
        g.text(s, if days.is_some() { "Last 7 days" } else { "Last 7 days: reading..." }, x, y + 8.0, w, f, t.ink, Align::Left);
        y += 29.0;
        for (d, b) in days.map_or(&[][..], |d| &d.1) { line(&if *d == date::today() { "Today".into() } else { date::weekday(*d) }, &if *b == 0 { "0".into() } else { sz(*b) }, &mut y) }
        y + 10.0 - y0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ui() -> Ui { Ui::new(Settings::load(None), true, std::sync::mpsc::channel().0, Default::default()) }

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
                u.snap.nets = vec![("n".into(), Days::from([(date::today(), (5, 7))]))];
                u.mouse = (w as f32 / 2.0, h as f32 / 2.0);
                for act in [Act::Table, Act::Limit, Act::Table, Act::Period(Period::Today), Act::Period(Period::Cycle)] {
                    u.run(act);
                    g.rt.BeginDraw();
                    u.draw(&s, &g, w as f32, h as f32);
                    u.draw_speed(&s, &g);
                    g.rt.EndDraw(None, None).unwrap();
                }
            }
        }
    }

    #[test]
    fn limit_warns() {
        let mut u = ui();
        u.settings.set("limit:", Some("10".into())).unwrap();
        for (gb, mark) in [(7.0, "\u{2713}"), (8.5, "\u{26a0} Close"), (10.5, "\u{26a0} Over")] {
            u.snap.nets = vec![("n".into(), Days::from([(date::today(), ((gb * GB) as u64, 0))]))];
            assert!(u.limit_text().1.starts_with(mark), "{}", u.limit_text().1);
        }
    }
}
