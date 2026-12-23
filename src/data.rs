//! Reads data use from Windows on its own thread, and works out app names and icons. Nothing leaves the PC.
use crate::date;
use crate::firewall::Blocked;
use crate::history::{add_rows, print, History, Hours, Rows};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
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
const KEEP_DAYS: i64 = 60; // Windows keeps about 60 days
pub const RECENT_MIN: i64 = 10; // "just used" looks this many minutes back
pub const ICON: u32 = 48;
pub const WM_DATA: u32 = WM_APP + 1;
const MINUTE: i64 = 600_000_000;

pub enum Cmd {
    Load { id: u32, from: i64, to: i64, net: String, refresh: bool, quiet: bool },
    /// Totals only, for alerts and the mini window while the main window is hidden.
    Totals,
    Detail { app: String, ids: HashSet<u32>, net: String },
    Insights { net: String, week: i64 },
    /// Nobody is at the PC any more (true), or someone is back (false).
    Away(bool),
}

pub enum Msg {
    Status(String),
    Snapshot(Snapshot),
    Apps(u32, Vec<App>),
    /// App, network, and its last days; None if they couldn't be read.
    Detail(String, String, Option<Vec<(i64, u64)>>),
    Insights(Insights),
    /// This load has finished, whether or not it worked.
    Idle(u32, bool),
    /// Questions answered by Windows and how many there are for this refresh.
    Progress(u32, u32),
    /// The same for older history, read in the background. 0 of 0 when finished.
    Older(u32, u32),
    /// Blocked apps, and what to say if a change didn't go through.
    Blocked(Option<Blocked>, String),
    /// The newest version on GitHub; None if it couldn't be asked.
    Update(Option<String>),
}

/// Hands a message to the window from any thread.
#[derive(Clone)]
pub struct Post { pub out: Sender<Msg>, pub window: usize }
impl Post {
    pub fn send(&self, m: Msg) {
        let _ = self.out.send(m);
        unsafe { let _ = PostMessageW(Some(HWND(self.window as *mut _)), WM_DATA, WPARAM(0), LPARAM(0)); }
    }
}

#[derive(Default, Clone)]
pub struct Snapshot {
    pub nets: Vec<(String, Arc<Days>, Arc<Hours>)>,
    pub current: Option<String>,
    pub adapter: Option<GUID>,
    pub metered: bool,
}

#[derive(Default)]
pub struct Insights { pub week: i64, pub week_apps: Vec<App>, pub recent: Vec<App>, pub idle: Vec<App> }

pub struct App {
    pub name: String,
    pub path: Option<String>,
    /// Every version of the exe that still exists.
    pub exes: Vec<String>,
    pub icon: Option<Arc<Vec<u8>>>,
    pub ids: HashSet<u32>,
    pub use_: Bytes,
    pub by_net: Vec<(String, u64)>,
}

#[derive(Clone)]
pub struct Info { name: String, path: Option<String>, icon: Option<Arc<Vec<u8>>> }

pub fn total(b: Bytes) -> u64 { b.0 + b.1 }
fn add(a: &mut Bytes, b: Bytes) { a.0 += b.0; a.1 += b.1; }
type Sums = HashMap<u32, Bytes>;
fn less(a: &Sums, b: &Sums) -> Sums {
    a.iter().map(|(k, v)| { let o = b.get(k).copied().unwrap_or_default(); (*k, (v.0.saturating_sub(o.0), v.1.saturating_sub(o.1))) }).filter(|x| total(x.1) > 0).collect()
}

/// Counts real answers only. `cap` is how far the current network may count.
struct Steps { done: u32, cap: u32, total: u32 }

pub struct Worker {
    post: Post,
    latest: Arc<AtomicU32>,
    demo: bool,
    /// Demo with waiting times, to look at the loading states.
    pub slow: bool,
    steps: Option<Steps>,
    older: u32,
    hist: History,
    profiles: HashMap<String, Vec<ConnectionProfile>>,
    /// Networks connected since the last refresh: the only ones whose numbers can have changed.
    touched: HashSet<String>,
    /// Saved networks still to be checked for use. None until the first load.
    queue: Option<Vec<String>>,
    /// Days that couldn't be read, so they aren't tried again and again.
    skip: HashSet<(String, i64, bool)>,
    /// Long spans read in one go, until their days have been read one by one.
    spans: HashMap<(String, i64, i64), Sums>,
    infos: HashMap<u32, Info>,
    recent: VecDeque<(i64, i64, Sums)>,
    away: Option<(i64, Sums)>,
    filled: bool,
    saved: i64,
}

impl Worker {
    /// `known`: networks remembered by older versions of the app.
    pub fn new(post: Post, latest: Arc<AtomicU32>, demo: bool, path: Option<PathBuf>, known: Vec<String>) -> Self {
        let mut hist = if demo { demo_history() } else { History::load(path) };
        for k in known { hist.nets.entry(k).or_default(); }
        Self { post, latest, demo, slow: false, steps: None, older: 0, hist, profiles: HashMap::new(), touched: HashSet::new(), queue: None, skip: HashSet::new(), spans: HashMap::new(), infos: HashMap::new(), recent: VecDeque::new(), away: None, filled: false, saved: 0 }
    }

    fn send(&self, m: Msg) { self.post.send(m) }
    fn say(&self, s: &str) { self.send(Msg::Status(s.into())) }

    pub fn run(mut self, cmds: Receiver<Cmd>) {
        unsafe { let _ = RoInitialize(RO_INIT_MULTITHREADED); }
        if !self.slow { self.snapshot() } // what was saved last time, before Windows is asked anything
        loop {
            // Older days and networks are read one at a time, only while nothing else is waiting.
            let cmd = if self.queue.is_some() && !self.filled {
                match cmds.try_recv() { Ok(c) => Some(c), Err(TryRecvError::Empty) => None, Err(_) => return }
            } else {
                match cmds.recv() { Ok(c) => Some(c), Err(_) => return }
            };
            match cmd {
                Some(Cmd::Load { id, from, to, net, refresh, quiet }) => {
                    if id != self.latest.load(Ordering::Relaxed) { continue }
                    self.steps = (!quiet).then_some(Steps { done: 0, cap: 0, total: 0 });
                    let done = self.load(id, from, to, &net, refresh, quiet);
                    self.steps = None;
                    self.send(Msg::Idle(id, done.is_ok()));
                    self.keep(false);
                    match done { Ok(()) => self.done(), Err(e) => self.say(&format!("Windows couldn't read everything: {}", e.message())) }
                }
                Some(Cmd::Totals) => if self.refresh().is_ok() { self.keep(false); self.done() },
                Some(Cmd::Detail { app, ids, net }) => {
                    let days = self.detail(&ids, &net).ok();
                    self.send(Msg::Detail(app, net, days));
                }
                Some(Cmd::Insights { net, week }) => { let i = self.insights(&net, week); self.send(Msg::Insights(i)) }
                Some(Cmd::Away(gone)) => self.set_away(gone),
                None => if self.backfill() {
                    self.older += 1;
                    let all = self.older + self.left();
                    if all >= 5 { self.send(Msg::Older(self.older, all)) }
                    self.keep(false);
                } else {
                    self.older = 0;
                    self.send(Msg::Older(0, 0));
                    self.filled = true;
                    self.spans.clear();
                    self.snapshot();
                    self.keep(true);
                    self.done();
                },
            }
        }
    }

    fn done(&self) { self.send(Msg::Status(if self.filled { format!("Updated {}", date::clock()) } else { "Up to date. Saving older history in the background...".into() })) }

    /// One more question answered.
    fn step(&mut self) {
        let Some(s) = self.steps.as_mut().filter(|s| s.done < s.cap) else { return };
        s.done += 1;
        let m = Msg::Progress(s.done, s.total);
        self.send(m);
    }
    fn expect(&mut self, more: u32, cap: u32) {
        let Some(s) = self.steps.as_mut() else { return };
        s.total = s.done + more;
        s.cap = s.done + cap;
        if s.total == 0 { return }
        let m = Msg::Progress(s.done, s.total);
        self.send(m);
    }

    /// Questions needed to bring one network up to date.
    fn plan(&self, net: &str) -> u32 {
        if !self.profiles.contains_key(net) { return 0 }
        let Some(n) = self.hist.nets.get(net).filter(|n| n.seen != 0) else { return 3 };
        let was = n.partial;
        2 + (was > date::today() - KEEP_DAYS && was < date::today() && n.apps.contains_key(&was)) as u32
    }
    /// Questions needed for the app list. A network never read before takes at least one.
    fn plan_apps(&self, net: &str, from: i64, to: i64) -> u32 {
        self.targets(net).iter().map(|n| match self.missing(n, from, to).len() as u32 {
            0 => (self.hist.nets[n].seen == 0 && self.profiles.contains_key(n)) as u32,
            k if k > 3 => 1,
            k => k,
        }).sum()
    }
    /// Background questions still to be asked.
    fn left(&self) -> u32 {
        let today = date::today();
        let hours: usize = self.hist.nets.iter().filter(|(n, _)| self.profiles.contains_key(*n)).map(|(n, h)| h.days.range(today + 1 - KEEP_DAYS..).filter(|(d, b)| total(**b) > 0 && !h.hours.contains_key(d) && !self.skip.contains(&(n.clone(), **d, false))).count().div_ceil(14)).sum();
        let apps: usize = self.hist.nets.keys().map(|n| self.missing(n, 0, today - 1).len()).sum();
        (hours + apps + self.queue.as_ref().map_or(0, Vec::len)) as u32
    }

    fn keep(&mut self, now: bool) {
        if !now && date::now() - self.saved < 2 * MINUTE { return }
        self.saved = date::now();
        if let Err(e) = self.hist.save() { self.say(&format!("Couldn't save the history: {e}")) }
    }

    fn snapshot(&self) {
        let (current, adapter, metered) = if self.demo { (Some("Home Wi-Fi".into()), None, false) } else { current() };
        let nets = self.hist.nets.iter().map(|(n, x)| (n.clone(), x.days.clone(), x.hours.clone())).collect();
        self.send(Msg::Snapshot(Snapshot { nets, current, adapter, metered }));
    }

    fn load(&mut self, id: u32, from: i64, to: i64, net: &str, refresh: bool, quiet: bool) -> Result<()> {
        let first = self.queue.is_none();
        // Saved numbers go on screen at once; the fresh ones follow.
        if !refresh && !(self.slow && first) && self.complete(net, from, to) { self.show_apps(id, from, to, net)? }
        let done = if first || refresh {
            if !quiet { self.say("Reading today's use...") }
            self.refresh_for(net, from, to)
        } else { Ok(()) };
        if id != self.latest.load(Ordering::Relaxed) { return Ok(()) }
        let apps = self.plan_apps(net, from, to);
        self.expect(apps, apps);
        self.show_apps(id, from, to, net)?;
        done
    }

    fn show_apps(&mut self, id: u32, from: i64, to: i64, net: &str) -> Result<()> {
        let mut per = Vec::new();
        let mut done = Ok(());
        // One network that can't be read shouldn't hide the others.
        for n in self.targets(net) { match self.app_sums(&n, from, to) { Ok(s) => per.push((n, s)), Err(e) => done = Err(e) } }
        let rows = self.merge(per);
        self.send(Msg::Apps(id, rows));
        done
    }

    fn targets(&self, net: &str) -> Vec<String> { self.hist.nets.keys().filter(|n| net.is_empty() || *n == net).cloned().collect() }

    /// Reads everything that can have changed since the last time.
    fn refresh(&mut self) -> Result<()> { self.refresh_for("", 1, 0) }

    /// `net`, `from` and `to` say which app list comes next, so that it is counted too.
    fn refresh_for(&mut self, net: &str, from: i64, to: i64) -> Result<()> {
        if self.demo {
            let slow = self.slow;
            self.queue.get_or_insert_with(|| if slow { (0..20).map(|i| format!("Demo {i}")).collect() } else { vec![] });
            if slow { self.expect(5, 5); for _ in 0..5 { std::thread::sleep(std::time::Duration::from_millis(900)); self.step() } }
            self.snapshot();
            return Ok(());
        }
        let mut map: HashMap<String, Vec<ConnectionProfile>> = HashMap::new();
        for p in NetworkInformation::GetConnectionProfiles()? {
            let Ok(n) = p.ProfileName() else { continue };
            let n = n.to_string_lossy();
            if !n.is_empty() { map.entry(n).or_default().push(p) }
        }
        self.profiles = map;
        let on = current().0;
        if self.queue.is_none() {
            // Any of these can have been used while the app was closed.
            self.touched.extend(self.hist.nets.keys().cloned());
            let all = self.hist.scanned != date::today();
            self.queue = Some(self.profiles.keys().filter(|n| !self.hist.nets.contains_key(*n) && (all || !self.hist.checked.contains(&print(n)))).cloned().collect());
        }
        if let Some(n) = &on { self.touched.insert(n.clone()); self.hist.nets.entry(n.clone()).or_default(); }
        self.snapshot(); // so the speed card follows a new connection at once
        let mut list: Vec<String> = self.touched.iter().cloned().collect();
        list.sort_by_key(|n| (Some(n) != on.as_ref(), n.clone()));
        let mut done = Ok(());
        for (i, n) in list.iter().cloned().enumerate() {
            let mine = self.plan(&n);
            let rest = mine + list[i + 1..].iter().map(|n| self.plan(n)).sum::<u32>() + if to >= from { self.plan_apps(net, from, to) } else { 0 };
            self.expect(rest, mine);
            match self.update(&n) { Ok(()) => { self.touched.remove(&n); } Err(e) => done = Err(e) }
            self.snapshot();
        }
        self.touched.extend(on);
        // A new day while running: yesterday is now complete and may have gaps to fill.
        if self.hist.scanned != date::today() { self.filled = false }
        self.remember();
        done
    }

    fn update(&mut self, net: &str) -> Result<()> {
        if !self.profiles.contains_key(net) { return Ok(()) } // forgotten in Windows, still in our history
        let (today, now) = (date::today(), date::now());
        let oldest = today + 1 - KEEP_DAYS;
        let seen = self.hist.nets.get(net).map_or(0, |n| n.seen);
        if seen == 0 {
            self.read_days(net)?;
            self.step();
            if self.hist.nets.get(net).and_then(|n| n.days.get(&today)).is_some_and(|b| total(*b) > 0) { self.read_hours(net, today, now)? }
        } else { self.read_hours(net, date::day_of(seen).clamp(oldest, today), now)? }
        self.step();
        let n = self.hist.nets.entry(net.into()).or_default();
        n.seen = now;
        let was = n.partial;
        if was >= oldest && was < today && n.apps.contains_key(&was) { self.read_apps(net, was)?; self.step() }
        if self.hist.nets[net].days.get(&today).is_some_and(|b| total(*b) > 0) { self.read_apps(net, today)? }
        self.step();
        self.hist.nets.get_mut(net).unwrap().partial = today;
        Ok(())
    }

    fn query(&self, net: &str, from: i64, to: i64, by: DataUsageGranularity) -> Result<Vec<Bytes>> {
        let mut sum: Vec<Bytes> = Vec::new();
        for p in self.profiles.get(net).into_iter().flatten() {
            let list = p.GetNetworkUsageAsync(time(from), time(to), by, NetworkUsageStates::default())?.join()?;
            for (i, u) in list.into_iter().enumerate() {
                if sum.len() <= i { sum.push((0, 0)) }
                add(&mut sum[i], (u.BytesReceived()?, u.BytesSent()?));
            }
        }
        Ok(sum)
    }

    fn read_days(&mut self, net: &str) -> Result<bool> {
        let from = date::today() + 1 - KEEP_DAYS;
        let list = self.query(net, date::start_of(from), date::now(), DataUsageGranularity::PerDay)?;
        let used = list.iter().any(|b| total(*b) > 0);
        if used { for (i, b) in list.into_iter().enumerate() { self.hist.put_day(net, from + i as i64, b) } }
        Ok(used)
    }

    fn read_hours(&mut self, net: &str, from: i64, to: i64) -> Result<()> {
        let start = date::start_of(from);
        let mut days: BTreeMap<i64, [Bytes; 24]> = BTreeMap::new();
        for (i, b) in self.query(net, start, to, DataUsageGranularity::PerHour)?.into_iter().enumerate() {
            let (d, h) = date::day_hour(start + i as i64 * 60 * MINUTE);
            add(&mut days.entry(d).or_insert([(0, 0); 24])[h], b);
        }
        for (d, h) in days { self.hist.put_hours(net, d, h) }
        Ok(())
    }

    fn ask_apps(&mut self, net: &str, from: i64, to: i64) -> Result<Sums> {
        let mut r = Sums::new();
        for p in self.profiles.get(net).cloned().into_iter().flatten() {
            for a in p.GetAttributedNetworkUsageAsync(time(from), time(to), NetworkUsageStates::default())?.join()? {
                let id = self.hist.id(&a.AttributionId()?.to_string_lossy());
                add(r.entry(id).or_default(), (a.BytesReceived()?, a.BytesSent()?));
            }
        }
        r.retain(|_, b| total(*b) > 0);
        Ok(r)
    }

    fn read_apps(&mut self, net: &str, day: i64) -> Result<()> {
        let r = self.ask_apps(net, date::start_of(day), date::start_of(day + 1).min(date::now()))?;
        let sum = |i: &mut dyn Iterator<Item = &Bytes>| i.map(|b| total(*b)).sum::<u64>();
        let n = self.hist.nets.entry(net.into()).or_default();
        let old = n.apps.get(&day).map_or(0, |o| sum(&mut o.iter().map(|x| &x.1)));
        if sum(&mut r.values()) >= old { n.apps.insert(day, r.into_iter().collect()); }
        Ok(())
    }

    /// Days in a span that were used but whose apps haven't been read, newest first.
    fn missing(&self, net: &str, from: i64, to: i64) -> Vec<i64> {
        let Some(n) = self.hist.nets.get(net) else { return vec![] };
        if self.demo || !self.profiles.is_empty() && !self.profiles.contains_key(net) { return vec![] }
        let from = from.max(date::today() + 1 - KEEP_DAYS);
        if from > to { return vec![] }
        n.days.range(from..=to).rev().filter(|(d, b)| total(**b) > 0 && !n.apps.contains_key(d) && !self.skip.contains(&(net.into(), **d, true))).map(|x| *x.0).collect()
    }
    fn complete(&self, net: &str, from: i64, to: i64) -> bool {
        let t = self.targets(net);
        t.iter().any(|n| !self.hist.nets[n].days.is_empty()) && t.iter().all(|n| self.missing(n, from, to).is_empty())
    }

    /// Bytes for each app on one network over whole days.
    fn app_sums(&mut self, net: &str, from: i64, to: i64) -> Result<Sums> {
        let gaps = self.missing(net, from, to);
        let mut r = Sums::new();
        let mut rest = from;
        if gaps.len() > 3 {
            // One question for the whole span is much quicker than one for each day.
            let (a, b) = (from.max(date::today() + 1 - KEEP_DAYS), to.min(date::today() - 1));
            let key = (net.to_string(), a, b);
            if !self.spans.contains_key(&key) { let s = self.ask_apps(net, date::start_of(a), date::start_of(b + 1))?; self.spans.insert(key.clone(), s); self.step() }
            r = self.spans[&key].clone();
            for (_, x) in self.hist.nets[net].apps.range(from..a) { add_rows(&mut r, x) }
            rest = b + 1;
        } else {
            for d in gaps { self.read_apps(net, d)?; self.step() }
        }
        if rest <= to { if let Some(n) = self.hist.nets.get(net) { for (_, x) in n.apps.range(rest..=to) { add_rows(&mut r, x) } } }
        Ok(r)
    }

    /// Does one small piece of background reading. False when there is nothing left.
    fn backfill(&mut self) -> bool {
        let today = date::today();
        let nets: Vec<String> = self.hist.nets.keys().cloned().collect();
        let oldest = today + 1 - KEEP_DAYS;
        // Hours first: a few questions fill the whole heatmap, while apps take one for each day.
        for n in nets.clone() {
            if !self.profiles.contains_key(&n) { continue }
            let h = &self.hist.nets[&n];
            let Some(d) = h.days.range(oldest..).rev().find(|(d, b)| total(**b) > 0 && !h.hours.contains_key(d) && !self.skip.contains(&(n.clone(), **d, false))).map(|x| *x.0) else { continue };
            let from = (d - 13).max(oldest);
            let end = date::start_of(d + 1).min(date::now());
            let _ = self.read_hours(&n, from, end);
            self.skip.insert((n.clone(), d, false)); // once is enough, whatever came back
            self.snapshot();
            return true;
        }
        let next = nets.iter().filter_map(|n| self.missing(n, 0, today - 1).first().map(|d| (*d, n.clone()))).max();
        if let Some((d, n)) = next {
            if self.read_apps(&n, d).is_err() { self.skip.insert((n, d, true)); }
            return true;
        }
        if self.slow { std::thread::sleep(std::time::Duration::from_millis(700)) }
        let Some(n) = self.queue.as_mut().and_then(Vec::pop) else {
            self.hist.scanned = today;
            return false;
        };
        if self.read_days(&n).unwrap_or(false) {
            self.hist.nets.entry(n.clone()).or_default().seen = date::now();
            let _ = self.update(&n);
            self.snapshot();
        }
        self.hist.checked.insert(print(&n));
        true
    }

    fn detail(&mut self, ids: &HashSet<u32>, net: &str) -> Result<Vec<(i64, u64)>> {
        let today = date::today();
        let mut out = Vec::new();
        for day in (today - 6..=today).rev() {
            let mut sum = 0;
            for n in self.targets(net) { sum += self.app_sums(&n, day, day)?.iter().filter(|(k, _)| ids.contains(*k)).map(|(_, b)| total(*b)).sum::<u64>() }
            out.push((day, sum));
        }
        Ok(out)
    }

    // ---- what just used data, and use while away ----

    /// Every app's total on all networks from one day until now.
    fn since(&self, day: i64) -> Sums {
        let mut r = Sums::new();
        for n in self.hist.nets.values() { for (_, x) in n.apps.range(day..) { add_rows(&mut r, x) } }
        r
    }

    fn remember(&mut self) {
        let (now, day) = (date::now(), date::today());
        while self.recent.get(1).is_some_and(|r| r.0 <= now - RECENT_MIN * MINUTE) { self.recent.pop_front(); }
        let s = self.since(day);
        self.recent.push_back((now, day, s));
    }

    fn just_used(&mut self) -> Sums {
        if self.demo { return DEMO_APPS.iter().take(5).map(|(n, k)| (self.hist.id(&format!("demo:{n}")), (k * k * 180_000, k * 90_000))).collect() }
        let (now, day) = (date::now(), date::today());
        if let Some(old) = self.recent.front().filter(|r| r.0 <= now - RECENT_MIN * MINUTE && r.1 == day) { return less(&self.since(day), &old.2) }
        // The app was opened a moment ago, so ask Windows.
        match current().0 { Some(n) => self.ask_apps(&n, now - RECENT_MIN * MINUTE, now).unwrap_or_default(), None => Sums::new() }
    }

    fn set_away(&mut self, gone: bool) {
        if self.demo || self.refresh().is_err() { return }
        if gone { let d = date::today(); self.away = Some((d, self.since(d))); return }
        self.back();
        self.keep(true);
    }

    /// Books what was used since everyone left.
    fn back(&mut self) {
        let Some((day, before)) = self.away.take() else { return };
        let used = less(&self.since(day), &before);
        let mut sum: Sums = Sums::new();
        if let Some(r) = self.hist.idle.get(&day) { add_rows(&mut sum, r) }
        add_rows(&mut sum, &used.into_iter().collect::<Rows>());
        if !sum.is_empty() { self.hist.idle.insert(day, sum.into_iter().collect()); }
    }

    fn insights(&mut self, net: &str, week: i64) -> Insights {
        let mut per = Vec::new();
        for n in self.targets(net) { let s = self.app_sums(&n, week, week + 6).unwrap_or_default(); per.push((n, s)) }
        let week_apps = self.merge(per);
        let recent = self.just_used();
        let recent = self.merge(vec![(String::new(), recent)]);
        let mut idle = Sums::new();
        for (_, r) in self.hist.idle.range(date::today() - 6..) { add_rows(&mut idle, r) }
        Insights { week, week_apps, recent, idle: self.merge(vec![(String::new(), idle)]) }
    }

    fn info(&mut self, id: u32) -> Info {
        let name = &self.hist.ids[id as usize];
        self.infos.entry(id).or_insert_with(|| resolve(name)).clone()
    }

    /// Joins networks and app versions into one row per app, biggest first.
    fn merge(&mut self, per: Vec<(String, Sums)>) -> Vec<App> {
        let ids: HashSet<u32> = per.iter().flat_map(|p| p.1.keys().copied()).collect();
        // An updated app's old .exe is often deleted, so borrow the name from a version that still exists.
        let mut alive: HashMap<String, Info> = HashMap::new();
        for id in &ids {
            let i = self.info(*id);
            if let Some(p) = i.path.as_deref().filter(|p| Path::new(p).exists()) { alive.insert(file_name(p), i.clone()); }
        }
        let mut rows: HashMap<String, App> = HashMap::new();
        for (net, list) in per {
            for (id, b) in list {
                let mut i = self.info(id);
                let exe = i.path.clone().filter(|p| Path::new(p).exists());
                if let Some(p) = i.path.clone().filter(|p| !Path::new(p).exists()) {
                    if let Some(x) = alive.get(&file_name(&p)) { i = x.clone() }
                }
                let row = rows.entry(i.name.to_lowercase()).or_insert_with(|| App { name: i.name, path: i.path, exes: Vec::new(), icon: None, ids: HashSet::new(), use_: (0, 0), by_net: Vec::new() });
                if row.icon.is_none() { row.icon = i.icon }
                if let Some(e) = exe.filter(|e| !row.exes.contains(e)) { row.exes.push(e) }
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

fn time(t: i64) -> DateTime { DateTime { universal_time: t } }
fn file_name(p: &str) -> String { p.rsplit('\\').next().unwrap_or(p).to_lowercase() }

/// The connected network, its adapter, and whether Windows treats it as limited.
fn current() -> (Option<String>, Option<GUID>, bool) {
    let Ok(p) = NetworkInformation::GetInternetConnectionProfile() else { return (None, None, false) };
    let limited = p.GetConnectionCost().and_then(|c| c.NetworkCostType()).is_ok_and(|t| t == NetworkCostType::Fixed || t == NetworkCostType::Variable);
    (p.ProfileName().ok().map(|n| n.to_string_lossy()), p.NetworkAdapter().and_then(|a| a.NetworkAdapterId()).ok(), limited)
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

fn demo_history() -> History {
    let mut h = History::default();
    let ids: Vec<(u32, u64)> = DEMO_APPS.iter().map(|(n, k)| (h.id(&format!("demo:{n}")), *k)).collect();
    let today = date::today();
    for (net, base) in DEMO_NETS {
        let mut seed = net.len() as u64 * 7919 + 17;
        let mut next = |n: u64| { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (seed >> 33) % n };
        for d in today - 219..=today {
            let base = (base << 20) * (100 + next(60)) / 130;
            // Busy evenings, a smaller morning peak, quiet nights.
            let mut hours = [(0, 0); 24];
            for (i, x) in hours.iter_mut().enumerate().take(if d == today { date::hour() + 1 } else { 24 }) {
                let w = [2, 1, 1, 1, 1, 2, 5, 10, 14, 12, 10, 11, 13, 12, 10, 11, 14, 20, 30, 40, 44, 38, 22, 8][i] * (40 + next(120)) * if d % 7 > 4 { 14 } else { 10 };
                *x = (base * w / 400_000, base * w / 400_000 * (8 + next(30)) / 100);
            }
            h.put_hours(net, d, hours);
            let t = h.nets[net].days[&d];
            let shares: Vec<u64> = ids.iter().map(|i| i.1 * (60 + next(80))).collect();
            let all: u64 = shares.iter().sum();
            h.nets.get_mut(net).unwrap().apps.insert(d, ids.iter().zip(shares).map(|(i, s)| (i.0, (t.0 * s / all, t.1 * s / all))).collect());
        }
    }
    for d in today - 6..=today { h.idle.insert(d, vec![(ids[2].0, (310 << 20, 120 << 20)), (ids[4].0, (140 << 20, 9 << 20)), (ids[3].0, (90 << 20, 2 << 20))]); }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(demo: bool) -> Worker { Worker::new(Post { out: std::sync::mpsc::channel().0, window: 0 }, Default::default(), demo, None, vec![]) }

    #[test]
    fn merge_adds_networks_and_sorts() {
        let mut w = worker(false);
        let (a, b) = (w.hist.id("demo:A"), w.hist.id("demo:B"));
        let per = |x, y| HashMap::from([(a, (x, 1)), (b, (y, 0))]);
        let r = w.merge(vec![("x".into(), per(5, 1)), ("y".into(), per(10, 2))]);
        assert_eq!((r[0].name.as_str(), r[0].use_, r[1].use_), ("A", (15, 2), (3, 0)));
        assert_eq!(r[0].by_net, vec![("y".to_string(), 11), ("x".to_string(), 6)]);
    }

    #[test]
    fn apps_add_up_to_the_days() {
        let mut w = worker(true);
        let t = date::today();
        for (from, to) in [(t, t), (t - 29, t), (t - 100, t - 70)] {
            let s = w.app_sums("Office", from, to).unwrap().values().map(|b| total(*b)).sum::<u64>();
            let d = w.hist.nets["Office"].days.range(from..=to).map(|b| total(*b.1)).sum::<u64>();
            assert!(d - s < 2 * 9 * (to - from + 1) as u64, "{s} of {d}"); // rounding only
        }
    }

    #[test]
    fn only_unread_days_are_missing() {
        let mut w = worker(false);
        let t = date::today();
        for d in [t - 80, t - 3, t - 2, t - 1] { w.hist.put_day("n", d, (5, 5)) }
        w.hist.put_day("n", t - 4, (0, 0)); // nothing used, nothing to ask
        w.hist.nets.get_mut("n").unwrap().apps.insert(t - 2, vec![]);
        assert_eq!(w.missing("n", 0, t), vec![t - 1, t - 3]); // and Windows has forgotten t - 80
        assert!(!w.complete("", t - 6, t) && w.complete("", t - 2, t - 2));
    }

    #[test]
    fn just_used_is_the_difference() {
        let mut w = worker(false);
        let t = date::today();
        let a = w.hist.id("demo:A");
        w.hist.nets.entry("n".into()).or_default().apps.insert(t, vec![(a, (100, 10))]);
        w.recent.push_back((date::now() - 11 * MINUTE, t, w.since(t)));
        w.hist.nets.get_mut("n").unwrap().apps.insert(t, vec![(a, (150, 12))]);
        assert_eq!(w.just_used(), HashMap::from([(a, (50, 2))]));
    }

    #[test]
    fn use_while_away_is_booked() {
        let mut w = worker(false);
        let t = date::today();
        let a = w.hist.id("demo:A");
        w.hist.nets.entry("n".into()).or_default().apps.insert(t, vec![(a, (100, 10))]);
        for (left, came) in [((100, 10), (150, 12)), ((150, 12), (160, 12)), ((160, 12), (160, 12))] {
            w.hist.nets.get_mut("n").unwrap().apps.insert(t, vec![(a, left)]);
            w.away = Some((t, w.since(t)));
            w.hist.nets.get_mut("n").unwrap().apps.insert(t, vec![(a, came)]);
            w.back();
        }
        assert_eq!(w.hist.idle[&t], vec![(a, (60, 2))]); // both absences together
        assert_eq!(w.insights("", t).idle[0].use_, (60, 2));
    }

    #[test]
    fn progress_counts_answers_and_never_passes_the_total() {
        let (out, rx) = std::sync::mpsc::channel();
        let mut w = Worker::new(Post { out, window: 0 }, Default::default(), true, None, vec![]);
        w.steps = Some(Steps { done: 0, cap: 0, total: 0 });
        w.step(); // nothing planned, nothing told
        w.expect(5, 3);
        for _ in 0..4 { w.step() } // one answer too many for this network
        w.expect(1, 1); // the first network needed less than planned
        w.step();
        let got: Vec<(u32, u32)> = rx.try_iter().filter_map(|m| if let Msg::Progress(a, b) = m { Some((a, b)) } else { None }).collect();
        assert_eq!(got, [(0, 5), (1, 5), (2, 5), (3, 5), (3, 4), (4, 4)]);
    }

    #[test]
    fn an_unreadable_network_does_not_hide_the_rest() {
        let (out, rx) = std::sync::mpsc::channel();
        let mut w = Worker::new(Post { out, window: 0 }, Default::default(), true, None, vec![]);
        w.show_apps(0, date::today(), date::today(), "").unwrap();
        assert!(matches!(rx.try_recv(), Ok(Msg::Apps(0, a)) if a.len() == DEMO_APPS.len()));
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
