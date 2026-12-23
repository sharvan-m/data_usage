//! Everything read so far, kept in `history.txt` next to the exe. A finished day never changes, so it is
//! read from Windows once. It is also how the app remembers more than the 60 days Windows keeps.
use crate::data::{total, Bytes, Days};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::Arc;

pub type Hours = BTreeMap<i64, [Bytes; 24]>;
pub type Rows = Vec<(u32, Bytes)>; // app number, bytes

#[derive(Default)]
pub struct Net {
    pub days: Arc<Days>,
    pub hours: Arc<Hours>,
    pub apps: BTreeMap<i64, Rows>,
    /// When the totals were last read; 0 means never.
    pub seen: i64,
    /// The last day whose apps were read before that day was over.
    pub partial: i64,
}

#[derive(Default)]
pub struct History {
    path: Option<PathBuf>,
    pub ids: Vec<String>,
    index: HashMap<String, u32>,
    pub nets: BTreeMap<String, Net>,
    /// Bytes used by each app while nobody was at the PC, by day.
    pub idle: BTreeMap<i64, Rows>,
    /// Fingerprints of the saved networks already checked for use, and the day of the last full check.
    pub checked: HashSet<u64>,
    pub scanned: i64,
    /// Each app's use in the last minutes. Only the Linux recorder writes these.
    pub minutes: VecDeque<(i64, Rows)>,
}

const HEAD: &str = "Data Usage history 1";

/// FNV-1a: names of networks that were never used here aren't worth writing down in the clear.
pub fn print(s: &str) -> u64 { s.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)) }

fn esc(s: &str) -> String { s.replace('%', "%25").replace('\t', "%09").replace('\n', "%0A").replace('\r', "%0D") }
fn unesc(s: &str) -> String { s.replace("%0D", "\r").replace("%0A", "\n").replace("%09", "\t").replace("%25", "%") }

fn rows(s: &str, n: usize) -> Rows {
    s.split(' ').filter_map(|x| { let mut p = x.split(':'); Some((p.next()?.parse().ok()?, (p.next()?.parse().ok()?, p.next()?.parse().ok()?))) }).filter(|r: &(u32, Bytes)| (r.0 as usize) < n).collect()
}
fn put_rows(t: &mut String, key: char, day: i64, r: &Rows) {
    let _ = write!(t, "{key}\t{day}\t");
    for (i, (id, b)) in r.iter().enumerate() { let _ = write!(t, "{}{id}:{}:{}", if i > 0 { " " } else { "" }, b.0, b.1); }
    t.push('\n');
}

pub fn add_rows(to: &mut HashMap<u32, Bytes>, r: &Rows) { for (id, b) in r { let e = to.entry(*id).or_default(); e.0 += b.0; e.1 += b.1 } }

impl History {
    pub fn load(path: Option<PathBuf>) -> Self {
        let mut h = Self { path, ..Default::default() };
        let text = h.path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let mut lines = text.lines();
        if lines.next() != Some(HEAD) { return h }
        let mut net = String::new();
        // A damaged line is skipped; that day is then simply read from Windows again.
        for l in lines { let _ = h.line(l, &mut net); }
        h
    }

    fn line(&mut self, l: &str, net: &mut String) -> Option<()> {
        let mut p = l.split('\t');
        let kind = p.next()?;
        let first = p.next()?;
        match kind {
            "i" => { self.id(&unesc(first)); }
            "scan" => self.scanned = first.parse().ok()?,
            "p" => { self.checked.insert(first.parse().ok()?); }
            "n" => {
                *net = unesc(first);
                let n = self.nets.entry(net.clone()).or_default();
                n.seen = p.next()?.parse().ok()?;
                n.partial = p.next()?.parse().ok()?;
            }
            "m" => { let r = rows(p.next()?, self.ids.len()); self.minutes.push_back((first.parse().ok()?, r)); }
            "z" => { let r = rows(p.next()?, self.ids.len()); self.idle.insert(first.parse().ok()?, r); }
            "d" => { let b = (p.next()?.parse().ok()?, p.next()?.parse().ok()?); Arc::make_mut(&mut self.nets.get_mut(net)?.days).insert(first.parse().ok()?, b); }
            "h" => {
                let v: Vec<u64> = p.next()?.split(' ').filter_map(|x| x.parse().ok()).collect();
                if v.len() != 48 { return None }
                Arc::make_mut(&mut self.nets.get_mut(net)?.hours).insert(first.parse().ok()?, std::array::from_fn(|i| (v[i * 2], v[i * 2 + 1])));
            }
            "a" => { let r = rows(p.next()?, self.ids.len()); self.nets.get_mut(net)?.apps.insert(first.parse().ok()?, r); }
            _ => {}
        }
        Some(())
    }

    fn text(&self) -> String {
        let mut t = format!("{HEAD}\n");
        for i in &self.ids { let _ = writeln!(t, "i\t{}", esc(i)); }
        let _ = writeln!(t, "scan\t{}", self.scanned);
        for p in &self.checked { let _ = writeln!(t, "p\t{p}"); }
        for (day, r) in &self.idle { put_rows(&mut t, 'z', *day, r) }
        for (at, r) in &self.minutes { put_rows(&mut t, 'm', *at, r) }
        for (name, n) in &self.nets {
            let _ = writeln!(t, "n\t{}\t{}\t{}", esc(name), n.seen, n.partial);
            for (d, b) in n.days.iter() { let _ = writeln!(t, "d\t{d}\t{}\t{}", b.0, b.1); }
            for (d, h) in n.hours.iter() {
                let _ = write!(t, "h\t{d}\t");
                for (i, b) in h.iter().enumerate() { let _ = write!(t, "{}{} {}", if i > 0 { " " } else { "" }, b.0, b.1); }
                t.push('\n');
            }
            for (d, r) in &n.apps { put_rows(&mut t, 'a', *d, r) }
        }
        t
    }

    /// Written to a second file first, so a crash can't leave half a history behind.
    pub fn save(&self) -> std::io::Result<()> {
        let Some(p) = &self.path else { return Ok(()) };
        let tmp = p.with_extension("new");
        std::fs::write(&tmp, self.text())?;
        std::fs::rename(tmp, p)
    }

    /// Takes over what the recorder has saved since.
    pub fn reload(&mut self) { *self = Self::load(self.path.take()) }

    /// Each app's use since a moment in the last few minutes.
    pub fn last_minutes(&self, from: i64) -> HashMap<u32, Bytes> {
        let mut sum = HashMap::new();
        for (_, r) in self.minutes.iter().filter(|m| m.0 >= from) { add_rows(&mut sum, r) }
        sum
    }

    /// Adds freshly counted bytes. What no app accounts for goes to the one without a name.
    #[cfg(any(target_os = "linux", test))]
    pub fn count(&mut self, net: &str, now: i64, all: Bytes, apps: Vec<(String, Bytes)>, away: bool) {
        let (day, hour) = crate::date::day_hour(now);
        let mut rows: HashMap<u32, Bytes> = HashMap::new();
        let mut left = all;
        for (a, b) in apps {
            // Packets also carry addresses, so apps can never have used more than the network did.
            let b = (b.0.min(left.0), b.1.min(left.1));
            left = (left.0 - b.0, left.1 - b.1);
            if total(b) > 0 { let id = self.id(&a); add_rows(&mut rows, &vec![(id, b)]) }
        }
        if total(left) > 0 { let id = self.id(""); add_rows(&mut rows, &vec![(id, left)]) }
        let rows: Rows = rows.into_iter().collect();
        let join = |to: &mut Rows| { let mut m = HashMap::new(); add_rows(&mut m, to); add_rows(&mut m, &rows); *to = m.into_iter().collect() };
        let n = self.nets.entry(net.into()).or_default();
        n.seen = now;
        let d = Arc::make_mut(&mut n.days).entry(day).or_default();
        *d = (d.0 + all.0, d.1 + all.1);
        let h = &mut Arc::make_mut(&mut n.hours).entry(day).or_insert([(0, 0); 24])[hour];
        *h = (h.0 + all.0, h.1 + all.1);
        join(n.apps.entry(day).or_default());
        if away { join(self.idle.entry(day).or_default()) }
        const MINUTE: i64 = 600_000_000;
        match self.minutes.back_mut().filter(|m| now - m.0 < MINUTE && now >= m.0) { Some(m) => join(&mut m.1), None => self.minutes.push_back((now, rows.clone())) }
        while self.minutes.front().is_some_and(|m| now - m.0 > 11 * MINUTE) { self.minutes.pop_front(); }
    }

    /// The number that stands for an app id.
    pub fn id(&mut self, s: &str) -> u32 {
        if let Some(i) = self.index.get(s) { return *i }
        let i = self.ids.len() as u32;
        self.ids.push(s.into());
        self.index.insert(s.into(), i);
        i
    }

    /// Stores a day's hours and total. Windows can forget (or be told to), so numbers never go down.
    pub fn put_hours(&mut self, net: &str, day: i64, h: [Bytes; 24]) {
        let sum = h.iter().fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        self.put_day(net, day, sum);
        let n = self.nets.entry(net.into()).or_default();
        let old: u64 = n.hours.get(&day).map_or(0, |h| h.iter().map(|b| total(*b)).sum());
        if total(sum) >= old { Arc::make_mut(&mut n.hours).insert(day, h); }
    }
    pub fn put_day(&mut self, net: &str, day: i64, b: Bytes) {
        let n = self.nets.entry(net.into()).or_default();
        if total(b) >= n.days.get(&day).map_or(0, |b| total(*b)) { Arc::make_mut(&mut n.days).insert(day, b); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_saving_and_damage() {
        let p = std::env::temp_dir().join(format!("data_usage_history_{}.txt", std::process::id()));
        let mut h = History::load(Some(p.clone()));
        let (a, b) = (h.id("one\\app.exe"), h.id("tab\tand 100%"));
        let mut hours = [(0, 0); 24];
        hours[5] = (7, 8);
        h.put_hours("odd\tname%09", 100, hours);
        h.nets.get_mut("odd\tname%09").unwrap().apps.insert(100, vec![(a, (1, 2)), (b, (3, 4))]);
        h.nets.get_mut("odd\tname%09").unwrap().seen = 55;
        h.idle.insert(100, vec![(b, (9, 9))]);
        h.checked.insert(print("x"));
        h.scanned = 99;
        h.save().unwrap();
        let r = History::load(Some(p.clone()));
        let n = &r.nets["odd\tname%09"];
        assert_eq!((n.days[&100], n.hours[&100][5], n.seen, r.scanned), ((7, 8), (7, 8), 55, 99));
        assert_eq!((&n.apps[&100], &r.ids, &r.idle, &r.checked), (&h.nets["odd\tname%09"].apps[&100], &h.ids, &h.idle, &h.checked));
        let t = std::fs::read_to_string(&p).unwrap();
        std::fs::write(&p, &t[..t.len() - 9]).unwrap(); // cut off mid-line
        assert_eq!(History::load(Some(p.clone())).nets["odd\tname%09"].days[&100], (7, 8));
        std::fs::write(&p, "something else").unwrap();
        assert!(History::load(Some(p.clone())).nets.is_empty());
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn counted_bytes_add_up() {
        let mut h = History::default();
        let now = crate::date::now();
        h.count("n", now, (100, 50), vec![("a".into(), (60, 10)), ("b".into(), (70, 10))], false);
        h.count("n", now + 20_000_000, (10, 0), vec![("a".into(), (10, 0))], true);
        let day = crate::date::day_of(now);
        assert_eq!(h.nets["n"].days.values().fold(0, |s, b| s + total(*b)), 160);
        assert_eq!(h.nets["n"].hours.values().flatten().fold(0, |s, b| s + total(*b)), 160);
        let mut sum = HashMap::new();
        for r in h.nets["n"].apps.values() { add_rows(&mut sum, r) }
        let of = |a: &str| sum[&(h.ids.iter().position(|i| i == a).unwrap() as u32)];
        assert_eq!((of("a"), of("b"), of("")), ((70, 10), (40, 10), (0, 30)));
        assert_eq!(h.last_minutes(now - 1).values().map(|b| total(*b)).sum::<u64>(), 160);
        assert_eq!(h.idle.range(day..).flat_map(|r| r.1).map(|r| total(r.1)).sum::<u64>(), 10);
        let mut again = History::default();
        let mut net = String::new();
        for l in h.text().lines().skip(1) { again.line(l, &mut net); }
        assert_eq!((again.minutes, again.idle), (h.minutes, h.idle));
    }

    #[test]
    fn numbers_never_go_down() {
        let mut h = History::default();
        h.put_day("n", 1, (10, 0));
        h.put_day("n", 1, (3, 0));
        assert_eq!(h.nets["n"].days[&1], (10, 0));
    }
}
