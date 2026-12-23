//! Movement on screen. Springs that never overshoot, so a progress bar can't show more than is done.
use std::collections::HashMap;

struct Spring { x: f32, v: f32, seen: u64, step: u64 }

#[derive(Default)]
pub struct Motion {
    springs: HashMap<String, Spring>,
    /// Whole pictures, and all pictures including those of the sidebar alone.
    frame: u64,
    step: u64,
    side: bool,
    last: i64,
    dt: f32,
    /// Off when Windows is set to show no animations: everything then jumps to its place.
    pub on: bool,
    /// Milliseconds until the next picture is needed, for the sidebar and for the rest; 0 when nothing moves.
    pub next: [u32; 2],
    main_at: i64,
}

impl Motion {
    /// Starts a new picture. `now` is in units of 100 ns.
    pub fn begin(&mut self, now: i64) {
        self.start(now);
        self.next = [0, 0];
        self.main_at = now;
        self.frame += 1;
        let f = self.frame;
        if f % 256 == 0 { self.springs.retain(|_, s| s.seen + 1 >= f) }
    }
    /// The same when only the sidebar is drawn again; everything else keeps its place.
    pub fn begin_side(&mut self, now: i64) { self.start(now); self.next[0] = 0 }
    /// True while drawing the sidebar.
    pub fn in_side(&mut self, yes: bool) { self.side = yes }
    pub fn pace(&self) -> u32 { match self.next { [0, b] => b, [a, 0] => a, [a, b] => a.min(b) } }
    /// Is it only the sidebar that needs a picture now?
    pub fn side_only(&self, now: i64) -> bool { self.next[0] > 0 && (self.next[1] == 0 || now - self.main_at < (self.next[1] as i64 - 4) * 10_000) }

    fn start(&mut self, now: i64) {
        self.dt = if self.next == [0, 0] { 1.0 / 60.0 } else { ((now - self.last) as f32 / 1e7).clamp(0.001, 0.05) };
        self.last = now;
        self.step += 1;
    }

    pub fn want(&mut self, ms: u32) { let n = &mut self.next[!self.side as usize]; *n = if *n == 0 { ms } else { ms.min(*n) } }

    /// Where something is now, if it was in the last picture.
    pub fn peek(&self, key: &str) -> Option<f32> { self.springs.get(key).filter(|s| s.seen + 1 >= self.frame).map(|s| s.x) }

    pub fn set(&mut self, key: &str, x: f32) { self.springs.insert(key.into(), Spring { x, v: 0.0, seen: self.frame, step: self.step }); }

    /// Moves toward `to` and returns place and speed per second. Things new on screen start in place.
    pub fn glide(&mut self, key: &str, to: f32, quick: f32, near: f32) -> (f32, f32) {
        if !self.on || self.peek(key).is_none() { self.set(key, to); return (to, 0.0) }
        let (dt, frame, step) = (self.dt, self.frame, self.step);
        let s = self.springs.get_mut(key).unwrap();
        s.seen = frame;
        if s.step != step {
            s.step = step;
            // Exact step of a critically damped spring, so slow computers see the same movement.
            let (d, e) = (s.x - to, (-quick * dt).exp());
            let k = s.v + quick * d;
            s.x = to + (d + k * dt) * e;
            s.v = (s.v - quick * k * dt) * e;
            if (s.x - to).abs() < near && s.v.abs() < near * quick { s.x = to; s.v = 0.0 }
        }
        let r = (s.x, s.v);
        if r != (to, 0.0) { self.want(16) }
        r
    }
}

/// Color between two 0xAARRGGBB colors.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    [24, 16, 8, 0].iter().fold(0, |c, s| { let (x, y) = ((a >> s & 255) as f32, (b >> s & 255) as f32); c | ((x + (y - x) * t).round() as u32) << s })
}
pub fn fade(c: u32, a: f32) -> u32 { (c & 0xffffff) | (((c >> 24) as f32 * a.clamp(0.0, 1.0)).round() as u32) << 24 }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glides_without_overshoot_then_rests() {
        let mut m = Motion { on: true, ..Default::default() };
        m.begin(0);
        assert_eq!(m.glide("a", 0.0, 20.0, 0.001), (0.0, 0.0));
        let (mut old, mut n) = (0.0, 0);
        loop {
            n += 1;
            m.begin(n * 160_000);
            let (x, _) = m.glide("a", 1.0, 20.0, 0.001);
            assert!(x >= old && x <= 1.0, "{old} {x}");
            old = x;
            if m.pace() == 0 { break }
        }
        assert!(old == 1.0 && (10..60).contains(&n), "{n}");
    }

    #[test]
    fn jumps_when_new_or_switched_off() {
        let mut m = Motion { on: true, ..Default::default() };
        for i in 0..3 { m.begin(i); }
        m.glide("a", 0.0, 20.0, 0.001);
        m.begin(4);
        m.begin(5); // not drawn for a picture: it left the screen
        assert_eq!(m.glide("a", 1.0, 20.0, 0.001).0, 1.0);
        m.on = false;
        m.begin(6);
        assert_eq!((m.glide("a", 0.0, 20.0, 0.001).0, m.pace()), (0.0, 0));
    }

    #[test]
    fn the_sidebar_moves_on_its_own() {
        let mut m = Motion { on: true, ..Default::default() };
        let draw = |m: &mut Motion, to: f32| { m.in_side(true); let x = m.glide("side", to, 20.0, 0.001).0; m.in_side(false); x };
        m.begin(0);
        draw(&mut m, 0.0);
        m.glide("main", 0.0, 20.0, 0.001);
        m.begin(160_000);
        draw(&mut m, 1.0);
        m.glide("main", 0.0, 20.0, 0.001);
        assert!(m.side_only(320_000));
        for i in 2..9 { m.begin_side(i * 160_000); draw(&mut m, 1.0); }
        m.begin(9 * 160_000);
        assert!(m.glide("main", 1.0, 20.0, 0.001).0 < 1.0); // still glides: it never left the screen
        assert!(!m.side_only(10 * 160_000));
    }

    #[test]
    fn colors() {
        assert_eq!(mix(0xff000000, 0xffffffff, 0.5), 0xff808080);
        assert_eq!(fade(0xff123456, 0.0), 0x00123456);
    }
}
