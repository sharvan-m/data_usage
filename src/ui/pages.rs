//! The Insights and Settings pages, the mini speed window, and hotspot mode.
use super::*;
use crate::data::{Insights, RECENT_MIN};

/// Marks a settings row that has a switch, or one button, instead of a list of choices.
const SWITCH: &str = "\u{1}";
const BUTTON: &str = "\u{2}";

/// Colors from "a little" to "a lot", one hue.
fn heat(dark: bool, v: f32) -> u32 {
    let (a, b) = if dark { ([0x17, 0x31, 0x24], [0x6a, 0xe8, 0x96]) } else { ([0xd6, 0xf1, 0xde], [0x0d, 0x5c, 0x2e]) };
    let mix = |i: usize| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * v.clamp(0.0, 1.0)) as u32;
    0xff000000 | mix(0) << 16 | mix(1) << 8 | mix(2)
}

pub struct Session { net: String, since: String, bytes: u64, told: u64 }

impl Ui {
    // ---- hotspot mode ----

    /// Is the connected network a hotspot with limited data? Windows' own "metered" mark counts unless overruled here.
    pub fn hotspot(&self) -> bool {
        let Some(n) = &self.snap.current else { return false };
        match self.settings.get(&format!("hotspot:{n}")) { Some("1") => true, Some("0") => false, _ => self.snap.metered }
    }

    /// Counts what this hotspot connection has used, and says so each time another step is passed.
    pub(super) fn count_session(&mut self, used: u64) -> Option<String> {
        if !self.hotspot() { self.session = None; return None }
        let net = self.snap.current.clone()?;
        if self.session.as_ref().is_none_or(|s| s.net != net) { self.session = Some(Session { net: net.clone(), since: date::clock(), bytes: 0, told: 0 }) }
        let step = self.settings.number("hotspotStep", 250) << 20;
        let s = self.session.as_mut()?;
        s.bytes += used;
        if step == 0 || s.bytes / step <= s.told { return None }
        s.told = s.bytes / step;
        Some(format!("{} used on {net} since {}.", sz(s.bytes), s.since))
    }
    pub(super) fn session_text(&self) -> Option<String> { self.session.as_ref().map(|s| format!("Hotspot: {} used since {}", sz(s.bytes), s.since)) }

    // ---- weekly summary ----

    fn week_compare(&self, week: i64) -> String {
        let end = (week + 6).min(date::today());
        let (now, before) = (total(self.sum(&self.net, week, end)), total(self.sum(&self.net, week - 7, end - 7)));
        if before == 0 || self.since() > week - 7 { return String::new() }
        let c = (now as f64 - before as f64) * 100.0 / before as f64;
        if c.abs() < 1.0 { "About the same as the week before".into() } else { format!("{:.0}% {} than the week before ({})", c.abs(), if c > 0.0 { "more" } else { "less" }, sz(before)) }
    }

    /// Last week in one sentence, once, the first time the app is open after the week has ended.
    pub fn weekly_note(&mut self) -> Option<String> {
        if !self.ready() || !self.status.starts_with("Updated") || !self.settings.on("weekly", true) { return None }
        let week = date::monday(date::today()) - 7;
        let told = self.settings.get("weekTold").and_then(|v| v.parse::<i64>().ok());
        if told.is_some_and(|t| t >= week) { return None }
        let _ = self.settings.set("weekTold", Some(week.to_string()));
        told?; // nothing on the very first run
        let used = total(self.nets_sum("", week, week + 6));
        (used > 0).then(|| format!("Last week ({} to {}): {}.", date::short(week), date::short(week + 6), sz(used)))
    }

    pub fn ask_insights(&self) { if self.page == Page::Insights { let _ = self.cmds.send(Cmd::Insights { net: self.net.clone(), week: self.week }); } }

    // ---- insights page ----

    pub(super) fn draw_insights(&mut self, s: &Shared, g: &Gfx, x: f32, right: f32, h: f32) {
        let t = self.theme();
        let who = if self.net.is_empty() { "All networks".to_string() } else { self.net.clone() };
        g.text(s, "Insights", x, 41.0, right - x, title(24), t.ink, Align::Left);
        g.text(s, &who, x, 73.0, right - x, text(13), t.ink2, Align::Left);
        let view = rect(x, 108.0, right - x + 14.0, h - 130.0);
        g.clip(view);
        self.panels[2] = Panel::default();
        let y0 = view.y - self.panels[1].scroll;
        let w = right - x;
        let cw = (w - 16.0) / 2.0;
        let info = std::mem::take(&mut self.insights);
        self.draw_recent(s, g, rect(x, y0, cw, 312.0), &info);
        self.draw_week(s, g, rect(x + cw + 16.0, y0, cw, 312.0), &view, &info);
        self.insights = info;
        let map = rect(x, y0 + 328.0, w, 272.0);
        self.draw_heat(s, g, map, &view);
        let info = std::mem::take(&mut self.insights);
        let idle = info.as_ref().map_or(&[][..], |i| &i.idle);
        let n = idle.len().min(4);
        let ih = if n == 0 { 92.0 } else { 74.0 + 40.0 * n as f32 };
        let c = rect(x, map.y + map.h + 16.0, w, ih);
        self.card(g, c);
        g.text(s, "Used while you were away", c.x + 23.0, c.y + 19.0, w - 200.0, bold(14), t.ink, Align::Left);
        let sum: u64 = idle.iter().map(|a| total(a.use_)).sum();
        if n > 0 { g.text(s, &format!("{} in the last 7 days", sz(sum)), c.x + 23.0, c.y + 19.0, w - 46.0, bold(14), t.ink, Align::Right); }
        let about = if LINUX { "After 5 minutes without mouse or keyboard, on all networks. Wayland desktops don't tell apps about this, so nothing is counted there." } else if n == 0 { "Nothing recorded yet. It counts once you haven't touched the PC for 5 minutes, while this app is running (videos don't count)." } else { "After 5 minutes without mouse or keyboard, on all networks. Videos don't count." };
        g.wrap(s, about, c.x + 23.0, c.y + 40.0, w - 46.0, text(13), t.ink2);
        let top = idle.first().map_or(1.0, |a| total(a.use_).max(1) as f64);
        for (i, a) in idle.iter().take(n).enumerate() { self.app_row(s, g, a, rect(c.x + 10.0, c.y + 64.0 + 40.0 * i as f32, w - 20.0, 40.0), top) }
        self.insights = info;
        g.unclip();
        self.finish_panel(g, 1, view, c.y + c.h - y0);
    }

    fn draw_recent(&self, s: &Shared, g: &Gfx, c: Rect, info: &Option<Insights>) {
        let t = self.theme();
        self.card(g, c);
        g.text(s, "What just used my data", c.x + 23.0, c.y + 19.0, c.w - 46.0, bold(14), t.ink, Align::Left);
        let list: Vec<&App> = info.as_ref().map_or(vec![], |i| i.recent.iter().filter(|a| total(a.use_) >= 10240).take(5).collect());
        let sum: u64 = info.as_ref().map_or(0, |i| i.recent.iter().map(|a| total(a.use_)).sum());
        let note = if info.is_none() { "Reading...".into() } else if list.is_empty() { format!("Almost nothing in the last {RECENT_MIN} minutes") } else { format!("{} in the last {RECENT_MIN} minutes, on all networks", sz(sum)) };
        g.text(s, &note, c.x + 23.0, c.y + 40.0, c.w - 46.0, text(13), t.ink2, Align::Left);
        let top = list.first().map_or(1.0, |a| total(a.use_).max(1) as f64);
        for (i, a) in list.iter().enumerate() { self.app_row(s, g, a, rect(c.x + 10.0, c.y + 74.0 + 42.0 * i as f32, c.w - 20.0, 40.0), top) }
        self.row_bones(g, "recent", info.is_some(), rect(c.x + 10.0, c.y + 74.0, c.w - 20.0, 212.0), 42.0, 5);
    }

    fn draw_week(&mut self, s: &Shared, g: &Gfx, c: Rect, view: &Rect, info: &Option<Insights>) {
        let t = self.theme();
        self.card(g, c);
        let (x, w, week) = (c.x + 23.0, c.w - 46.0, self.week);
        let today = date::today();
        let end = (week + 6).min(today);
        g.text(s, "Weekly summary", x, c.y + 19.0, w - 120.0, bold(14), t.ink, Align::Left);
        // [<]  14 Dec to 20 Dec  [>]
        let span = format!("{} to {}", date::short(week), date::short(week + 6));
        let which = match (date::monday(today) - week) / 7 { 0 => "This week so far".into(), 1 => "Last week".into(), n => format!("{n} weeks ago") };
        let nav = rect(x, c.y + 48.0, w, 34.0);
        g.fill(nav, 9.0, t.page);
        self.button(s, g, rect(nav.x, nav.y, 44.0, nav.h), view, "\u{e76b}", Act::Week(-1));
        self.button(s, g, rect(nav.x + nav.w - 44.0, nav.y, 44.0, nav.h), view, "\u{e76c}", Act::Week(1));
        g.text(s, &which, x, c.y + 20.0, w, text(13), t.ink2, Align::Right);
        g.text(s, &span, nav.x + 48.0, nav.y + 7.0, nav.w - 96.0, bold(14), t.ink, Align::Center);
        let used = self.sum(&self.net, week, end);
        g.text(s, &sz(total(used)), x, c.y + 90.0, w, title(28), t.ink, Align::Left);
        g.text(s, &self.week_compare(week), x, c.y + 127.0, w, text(13), t.ink2, Align::Left);
        let busy = (week..=end).max_by_key(|d| total(self.sum(&self.net, *d, *d))).filter(|_| total(used) > 0);
        let net = self.snap.nets.iter().max_by_key(|n| total(sum(&n.1, week, end))).filter(|_| total(used) > 0);
        let mut rows: Vec<(String, String)> = vec![("Busiest day".into(), busy.map_or("None".into(), |d| format!("{}, {}", date::weekday(d), sz(total(self.sum(&self.net, d, d))))))];
        if self.net.is_empty() { rows.push(("Most used network".into(), net.map_or("None".into(), |n| format!("{}, {}", n.0, sz(total(sum(&n.1, week, end))))))) }
        rows.push(("Daily average".into(), size(total(used) as f64 / (end - week + 1).max(1) as f64)));
        match info.as_ref().filter(|i| i.week == week) {
            Some(i) => for (k, a) in i.week_apps.iter().take(3).enumerate() { rows.push((format!("App number {}", k + 1), format!("{}, {}", a.name, sz(total(a.use_))))) },
            None => rows.push(("Apps".into(), "reading...".into())),
        }
        for (i, (l, v)) in rows.iter().enumerate() {
            let y = c.y + 156.0 + 23.0 * i as f32;
            let lw = g.text(s, l, x, y, w, text(13), t.ink2, Align::Left);
            g.text(s, v, x + lw + 12.0, y, w - lw - 12.0, text(13), t.ink, Align::Right);
        }
    }

    /// Average use for each hour of the week over the last 4 weeks.
    fn heat_grid(&self) -> [[f64; 24]; 7] {
        let mut m = [[0f64; 24]; 7];
        let today = date::today();
        let first = (today - 28).max(self.since());
        for (_, _, hours) in self.snap.nets.iter().filter(|n| self.net.is_empty() || n.0 == self.net) {
            for (d, h) in hours.range(first..today) { for (i, b) in h.iter().enumerate() { m[(d % 7) as usize][i] += total(*b) as f64 } }
        }
        for (wd, row) in m.iter_mut().enumerate() {
            let n = (first..today).filter(|d| d % 7 == wd as i64).count().max(1) as f64;
            for v in row { *v /= n }
        }
        m
    }

    fn draw_heat(&mut self, s: &Shared, g: &Gfx, c: Rect, view: &Rect) {
        let t = self.theme();
        self.card(g, c);
        g.text(s, "When you use the most", c.x + 23.0, c.y + 19.0, c.w - 46.0, bold(14), t.ink, Align::Left);
        let m = self.heat_grid();
        let max = m.iter().flatten().fold(0f64, |a, b| a.max(*b));
        let note = if max > 0.0 { "Average for each hour of the week, last 4 weeks" } else { "Fills in once your history has been read" };
        g.text(s, note, c.x + 23.0, c.y + 40.0, c.w - 300.0, text(13), t.ink2, Align::Left);
        if max > 0.0 {
            let x = c.x + c.w - 185.0;
            for i in 0..5 { g.fill(rect(x + 20.0 * i as f32, c.y + 25.0, 18.0, 10.0), 2.0, heat(self.dark, i as f32 / 4.0)) }
            g.text(s, "0", x - 30.0, c.y + 21.0, 24.0, text(11), t.ink2, Align::Right);
            g.text(s, &size(max), x + 106.0, c.y + 21.0, 60.0, text(11), t.ink2, Align::Left);
        }
        let a = rect(c.x + 63.0, c.y + 72.0, c.w - 86.0, 154.0);
        let (cw, ch) = (a.w / 24.0, 22.0);
        self.chart = a.cut(view);
        self.grid = (a, 24, 7);
        let over = (self.chart.has(self.mouse) && self.drag.is_none()).then(|| ((((self.mouse.1 - a.y) / ch) as usize).min(6), (((self.mouse.0 - a.x) / cw) as usize).min(23)));
        for (wd, row) in m.iter().enumerate() {
            g.text(s, date::WEEKDAYS[wd], c.x + 23.0, a.y + ch * wd as f32 + 2.0, 36.0, text(12), t.ink, Align::Left);
            for (hr, v) in row.iter().enumerate() {
                let r = rect(a.x + cw * hr as f32, a.y + ch * wd as f32, cw - 2.0, ch - 2.0);
                // Square root: otherwise one huge download would leave everything else looking empty.
                g.fill(r, 3.0, if *v < 1024.0 { t.grid } else { heat(self.dark, (v / max).sqrt() as f32) });
                if over == Some((wd, hr)) { g.outline(r, 3.0, 2.0, t.ink) }
            }
        }
        for hr in (0..24).step_by(3) { g.text(s, &date::hour_name(hr), a.x + cw * hr as f32, a.y + a.h + 5.0, 60.0, text(12), t.ink, Align::Left); }
        if let Some((wd, hr)) = over {
            let line = format!("{} {} to {}", date::WEEKDAYS[wd], date::hour_name(hr), date::hour_name(hr + 1));
            let (tw, th) = (150.0, 44.0);
            let tx = (a.x + cw * (hr + 1) as f32 + 6.0).min(a.x + a.w - tw);
            let ty = if wd < 3 { a.y + ch * (wd + 1) as f32 + 4.0 } else { a.y + ch * wd as f32 - th - 6.0 };
            let r = rect(tx, ty, tw, th);
            g.fill(r, 6.0, t.card);
            g.outline(r, 6.0, 1.0, t.base);
            g.text(s, &line, r.x + 10.0, r.y + 5.0, tw - 16.0, text(12), t.ink2, Align::Left);
            g.text(s, &format!("{} on average", size(m[wd][hr])), r.x + 10.0, r.y + 22.0, tw - 16.0, text(12), t.ink, Align::Left);
        }
    }

    // ---- settings page ----

    pub(super) fn draw_settings(&mut self, s: &Shared, g: &Gfx, x: f32, right: f32, h: f32) {
        let t = self.theme();
        self.chart = Rect::default();
        self.panels[2] = Panel::default();
        g.text(s, "Settings", x, 41.0, right - x, title(24), t.ink, Align::Left);
        let help = if !self.block_note.is_empty() { self.block_note.clone() } else if self.help.is_empty() { "Changes are saved right away".to_string() } else { self.help.clone() };
        g.text(s, &help, x, 73.0, right - x, text(13), t.ink2, Align::Left);

        let set = |k: &'static str, now: String, list: &[(&'static str, &'static str)]| -> Vec<(String, Act, bool)> { list.iter().map(|(l, v)| (l.to_string(), Act::Set(k, v), now == *v)).collect() };
        let flag = |k: &'static str, default: bool| vec![(SWITCH.to_string(), Act::Toggle(k, default), self.settings.on(k, default))];
        let blocked: Vec<String> = self.blocked.iter().flat_map(|b| b.paths.iter().cloned()).collect();
        let theme = match self.settings.theme() { None => "auto", Some(false) => "light", Some(true) => "dark" };
        let day = self.settings.cycle_day();
        let on = self.snap.current.clone();
        let spot = on.as_ref().map(|n| { let v = self.settings.get(&format!("hotspot:{n}")).unwrap_or("auto"); [("Auto", "auto"), ("Off", "0"), ("On", "1")].map(|(l, k)| (l.to_string(), Act::Hotspot(k), v == k)).to_vec() }).unwrap_or_default();
        let since = if self.since() == i64::MAX { "Nothing saved yet".to_string() } else { format!("Your history goes back to {} {} and keeps growing. {}", date::long(self.since()), date::civil(self.since()).0, if LINUX { "Linux keeps none itself, so it began with this app." } else { "Windows itself forgets after about 60 days." }) };
        type Row = (String, String, Vec<(String, Act, bool)>);
        let row = |a: &str, b: &str, o: Vec<(String, Act, bool)>| -> Row { (a.into(), b.into(), o) };
        let mut groups: Vec<(&str, Vec<Row>)> = vec![
            ("General", vec![
                row("Refresh automatically", "How often the numbers update while the window is open", set("refresh", self.settings.refresh().to_string(), &[("Off", "0"), ("10 s", "10"), ("30 s", "30"), ("1 min", "60"), ("5 min", "300")])),
                row("Theme", "Colors of the app", set("theme", theme.into(), &[(if LINUX { "System" } else { "Windows" }, "auto"), ("Light", "light"), ("Dark", "dark")])),
                if LINUX { row("Keep recording when closed", "Linux doesn't save this itself: data is only counted while the small recorder runs", flag("tray", true)) }
                else { row("Keep running when closed", "The close button hides the app next to the clock, so alerts and idle usage keep working", flag("tray", false)) },
                if LINUX { row("Record from sign-in", "Starts the recorder when you sign in, without opening this window", vec![(SWITCH.into(), Act::Startup, self.startup)]) }
                else { row("Start with Windows", "Opens next to the clock when you sign in", vec![(SWITCH.into(), Act::Startup, self.startup)]) },
            ]),
            ("Limits and alerts", vec![
                row("Month starts on day", "The day your data plan renews. Used by \"This month\", \"Last month\" and data limits.", vec![("\u{2212}".into(), Act::StartDay(-1), false), (day.to_string(), Act::StartDay(0), true), ("+".into(), Act::StartDay(1), false)]),
                row("Limit alerts", "A notification at 80% and 100% of a data limit", flag("alerts", true)),
                row("Weekly summary", "A notification with last week's total when a new week starts", flag("weekly", true)),
            ]),
            ("Hotspot mode", vec![
                (on.as_ref().map_or("Not connected".into(), |n| format!("{n} is a hotspot")), "For a phone's hotspot or other limited data. Auto uses the \"metered\" setting of your system.".into(), spot),
                row("Tell me every", "A notification each time this much is used on a hotspot", set("hotspotStep", self.settings.number("hotspotStep", 250).to_string(), &[("Off", "0"), ("100 MB", "100"), ("250 MB", "250"), ("500 MB", "500"), ("1 GB", "1024")])),
            ]),
            ("Mini speed window", vec![
                row("Show it now", if self.hotkey { "Stays above other apps. Ctrl+Alt+N shows or hides it from anywhere. Drag to move, double-click to open the app." } else { "Stays above other apps. Another app already uses Ctrl+Alt+N, so switch it here or next to the clock." }, flag("mini", false)),
            ]),
            ("Blocked apps", if blocked.is_empty() { vec![row("None", "To block an app, open it in the Apps list and choose \"Block internet\".", vec![])] } else { blocked.iter().map(|p| {
                let file = p.rsplit('\\').next().unwrap_or(p);
                (file.to_string(), p.clone(), vec![(BUTTON.to_string() + "Allow internet", Act::Unblock(p.clone()), false)])
            }).collect() }),
            ("Updates", vec![
                row("Download updates automatically", "Asks GitHub once a day. Nothing about you or your usage is sent.", flag("updates", true)),
                row(&format!("Version {}", update::MINE), if self.update_note.is_empty() { "Not checked yet" } else { &self.update_note }, match self.update_button() { Some((l, a)) => vec![(BUTTON.to_string() + if a == Act::Restart { &l } else { "Get it" }, a, false)], None if self.update.is_some() => vec![], None => vec![(BUTTON.to_string() + "Check now", Act::CheckUpdate, false)] }),
            ]),
            ("Saved history", vec![row("Kept on this PC only", &since, vec![(BUTTON.to_string() + "Open folder", Act::Folder, false)])]),
        ];
        // Parts that only Windows has.
        if LINUX { groups.retain(|g| g.0 != "Mini speed window" && g.0 != "Blocked apps") }
        const ROW: f32 = 60.0;
        let view = rect(x, 104.0, right - x + 14.0, h - 126.0);
        g.clip(view);
        let y0 = view.y - self.panels[1].scroll;
        let mut y = y0;
        let w = (right - x).min(860.0);
        for (name, rows) in groups {
            g.text(s, name, x + 4.0, y + 6.0, w, bold(13), t.ink2, Align::Left);
            let c = rect(x, y + 30.0, w, ROW * rows.len() as f32 + 4.0);
            self.card(g, c);
            y = c.y + 2.0;
            for (i, (label, about, options)) in rows.into_iter().enumerate() {
                if i > 0 { g.fill(rect(c.x + 23.0, y, c.w - 46.0, 1.0), 0.0, t.line) }
                let widths: Vec<f32> = options.iter().map(|o| match o.0.chars().count() { 0..=2 => 40.0, 3..=5 => 54.0, 6..=8 => 70.0, _ => 96.0 }).collect();
                let single = options.first().is_some_and(|o| o.0 == SWITCH || o.0.starts_with(BUTTON));
                let sw = if single { if options[0].0 == SWITCH { 80.0 } else { 122.0 } } else if widths.is_empty() { 0.0 } else { widths.iter().sum::<f32>() + 6.0 };
                let sr = rect(c.x + c.w - 23.0 - sw, y + 13.0, sw, 34.0);
                let tw = sr.x - c.x - 39.0;
                let two = s.wrapped_height(&about, text(12), tw) > 20.0;
                g.text(s, &label, c.x + 23.0, y + if two { 5.0 } else { 12.0 }, tw, bold(14), t.ink, Align::Left);
                g.wrap(s, &about, c.x + 23.0, y + if two { 24.0 } else { 32.0 }, tw, text(12), t.ink2);
                if single {
                    let (label, act, on) = options.into_iter().next().unwrap();
                    match label.strip_prefix(BUTTON) { Some(l) => self.button(s, g, sr, &view, l, act), None => self.toggle(s, g, sr, &view, act, on) }
                } else if !options.is_empty() { self.switch(s, g, sr, &view, options.into_iter().zip(widths)) }
                y += ROW;
            }
            y = c.y + c.h + 12.0;
        }
        if !LINUX { self.button(s, g, rect(x, y + 4.0, 190.0, 32.0), &view, "Windows data settings", Act::WinSettings); y += 44.0 }
        g.unclip();
        self.finish_panel(g, 1, view, y - y0);
    }

    /// An on/off switch, with the word next to it.
    fn toggle(&mut self, s: &Shared, g: &Gfx, r: Rect, clip: &Rect, act: Act, on: bool) {
        let t = self.theme();
        let key = format!("{act:?}");
        self.zone(r, clip, act);
        let p = rect(r.x + r.w - 44.0, r.y + (r.h - 24.0) / 2.0, 44.0, 24.0);
        // The knob is squashed flat and long by its own speed, and round again when it arrives.
        let (k, v) = self.glide(&key, on as u32 as f32, 20.0, 0.004);
        let squash = (v.abs() * 1.1).min(8.0);
        let (kw, kh) = (18.0 + squash, 18.0 - squash * 0.45);
        g.fill(p, 12.0, mix(t.base, ACCENT, k));
        g.fill(rect(p.x + 3.0 + (p.w - 6.0 - kw) * k, p.y + (p.h - kh) / 2.0, kw, kh), kh / 2.0, WHITE);
        g.text(s, if on { "On" } else { "Off" }, r.x, r.y + (r.h - 17.0) / 2.0, r.w - 53.0, text(13), if on { t.ink } else { t.ink2 }, Align::Right);
    }

    // ---- mini speed window ----

    pub fn draw_mini(&self, s: &Shared, g: &Gfx, w: f32, h: f32) {
        let t = self.theme();
        g.fill(rect(0.0, 0.0, w, h), 0.0, t.card);
        g.outline(rect(0.5, 0.5, w - 1.0, h - 1.0), 8.0, 1.0, t.base);
        let now = self.counters.and(self.speeds.back());
        for (i, (arrow, color, v)) in [("\u{2193}", t.down, now.map(|n| n.0)), ("\u{2191}", t.up, now.map(|n| n.1))].into_iter().enumerate() {
            let x = 12.0 + 104.0 * i as f32;
            g.text(s, arrow, x, 7.0, 16.0, bold(15), color, Align::Left);
            g.text(s, &v.map_or("\u{2013}".into(), speed), x + 17.0, 7.0, 84.0, bold(15), t.ink, Align::Left);
        }
        let note = match self.session_text() { Some(n) => n, None if self.ready() => format!("Today: {}", sz(total(self.nets_sum("", date::today(), date::today())))), None => "\u{2026}".into() };
        g.text(s, &note, 12.0, 31.0, w - 24.0, text(12), t.ink2, Align::Left);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotspot_reports_each_step_once() {
        let mut u = super::super::tests::ui();
        u.snap.current = Some("Phone".into());
        assert!(u.count_session(1 << 40).is_none()); // not a hotspot
        u.run(Act::Hotspot("1"));
        let mb = 1 << 20;
        assert_eq!([100, 100, 100, 100, 700].map(|m| u.count_session(m * mb).is_some()), [false, false, true, false, true]);
        u.snap.current = Some("Home".into());
        assert!(u.count_session(1 << 40).is_none() && u.session.is_none());
        u.snap.metered = true; // Windows says it is limited
        assert!(u.hotspot());
        u.run(Act::Hotspot("0"));
        assert!(!u.hotspot());
    }

    #[test]
    fn heat_is_an_average_per_weekday() {
        let mut u = super::super::tests::ui();
        let t = date::today();
        let mut h = crate::history::Hours::new();
        let mut day = [(0, 0); 24];
        day[20] = (4000, 0);
        h.insert(t - 7, day);
        u.snap.nets = vec![("n".into(), Days::from([(t - 28, (0, 0)), (t - 7, (4000, 0))]).into(), h.into())];
        assert_eq!(u.heat_grid()[(t % 7) as usize][20], 1000.0); // once in four weeks
    }

    #[test]
    fn week_is_told_once() {
        let mut u = super::super::tests::ui();
        let last = date::monday(date::today()) - 7;
        u.snap.nets = vec![("n".into(), Days::from([(last, (5 << 30, 0))]).into(), Default::default())];
        u.status = "Updated".into();
        assert!(u.weekly_note().is_none()); // first run
        u.settings.set("weekTold", Some((last - 7).to_string())).unwrap();
        assert!(u.weekly_note().unwrap().contains("5.0 GB"));
        assert!(u.weekly_note().is_none());
    }
}
