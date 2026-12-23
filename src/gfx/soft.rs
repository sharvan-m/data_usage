//! Drawing without any help from the system: used on Linux, where there is no Direct2D.
//! Pictures are kept as blue, green, red, alpha, which is what X11 wants and how icons are stored.
use super::{rect, Align, Font, Rect};
use cosmic_text::{Attrs, Buffer, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, Metrics, PhysicalGlyph, Shaping, SwashCache, SwashContent, Weight, Wrap};
use std::cell::{Ref, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use tiny_skia::*;

struct Laid { glyphs: Vec<PhysicalGlyph>, width: f32, height: f32 }

pub struct Shared {
    fonts: RefCell<FontSystem>,
    shapes: RefCell<SwashCache>,
    family: String,
    /// Wide fonts are drawn a little smaller, so that everything fits as it was designed to.
    fit: f32,
    /// Text already laid out, as most of it is the same in the next picture.
    laid: RefCell<HashMap<(String, Font, u32, u32, bool), Rc<Laid>>>,
}

impl Shared {
    /// `family`: the font people chose for their desktop.
    pub fn new(family: Option<String>) -> Self {
        let mut fonts = FontSystem::new();
        let has = |f: &FontSystem, n: &str| f.db().faces().any(|x| x.families.iter().any(|y| y.0.eq_ignore_ascii_case(n)));
        let family = family.into_iter().chain(["Inter", "Cantarell", "Noto Sans", "Ubuntu", "Segoe UI", "DejaVu Sans", "Liberation Sans"].map(String::from)).find(|n| has(&fonts, n)).unwrap_or_default();
        if !family.is_empty() { fonts.db_mut().set_sans_serif_family(&family) }
        let mut s = Self { fonts: RefCell::new(fonts), shapes: RefCell::new(SwashCache::new()), family, fit: 1.0, laid: Default::default() };
        // This line is 130 wide in the font the layout was made with.
        let wide = s.layout("Click an app for details", super::text(13), 1000.0, 1.0, false).width;
        if wide > 0.0 { s.fit = (130.0 / wide).clamp(0.8, 1.0) }
        s.laid.borrow_mut().clear();
        s
    }

    fn layout(&self, s: &str, f: Font, width: f32, scale: f32, wrap: bool) -> Rc<Laid> {
        let key = (s.to_string(), f, width.to_bits(), scale.to_bits(), wrap);
        if let Some(x) = self.laid.borrow().get(&key) { return x.clone() }
        let size = f.size as f32 / 10.0 * scale;
        let line = (size * 1.33).round();
        let mut b = Buffer::new_empty(Metrics::new(size * self.fit, line));
        b.set_wrap(if wrap { Wrap::WordOrGlyph } else { Wrap::None });
        if !wrap { b.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1))) }
        b.set_size(Some((width * scale).max(1.0).ceil()), None);
        let family = if self.family.is_empty() { Family::SansSerif } else { Family::Name(&self.family) };
        b.set_text(s, &Attrs::new().family(family).weight(if f.bold { Weight::SEMIBOLD } else { Weight::NORMAL }), Shaping::Advanced, None);
        b.shape_until_scroll(&mut self.fonts.borrow_mut(), false);
        let mut l = Laid { glyphs: Vec::new(), width: 0.0, height: 0.0 };
        for r in b.layout_runs() {
            l.width = l.width.max(r.line_w / scale);
            l.height += r.line_height / scale;
            l.glyphs.extend(r.glyphs.iter().map(|g| g.physical((0.0, r.line_y.round()), 1.0)));
        }
        let l = Rc::new(l);
        let mut all = self.laid.borrow_mut();
        if all.len() >= 400 { all.clear() }
        all.insert(key, l.clone());
        l
    }

    pub fn wrapped_height(&self, s: &str, f: Font, width: f32) -> f32 { self.layout(s, f, width, 1.0, true).height }
}

/// A part of the picture that may be drawn on. The mask is only made when a shape really crosses the edge.
struct Clip { r: Rect, round: Option<Mask>, mask: Option<Mask> }

pub struct Gfx { px: RefCell<Pixmap>, scale: f32, clips: RefCell<Vec<Clip>> }

fn round_path(r: Rect, radius: f32) -> Option<Path> {
    let q = radius.min(r.w / 2.0).min(r.h / 2.0);
    let sk = tiny_skia::Rect::from_xywh(r.x, r.y, r.w, r.h)?;
    if q <= 0.0 { return Some(PathBuilder::from_rect(sk)) }
    let (x, y, x2, y2, k) = (r.x, r.y, r.x + r.w, r.y + r.h, q * 0.447_715_3);
    let mut p = PathBuilder::new();
    p.move_to(x + q, y);
    p.line_to(x2 - q, y);
    p.cubic_to(x2 - k, y, x2, y + k, x2, y + q);
    p.line_to(x2, y2 - q);
    p.cubic_to(x2, y2 - k, x2 - k, y2, x2 - q, y2);
    p.line_to(x + q, y2);
    p.cubic_to(x + k, y2, x, y2 - k, x, y2 - q);
    p.line_to(x, y + q);
    p.cubic_to(x, y + k, x + k, y, x + q, y);
    p.close();
    p.finish()
}

/// Colours are 0xAARRGGBB; red and blue change places here (see the top of this file).
fn paint(c: u32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c as u8, (c >> 8) as u8, (c >> 16) as u8, (c >> 24) as u8);
    p.anti_alias = true;
    p
}

impl Gfx {
    pub fn new(w: u32, h: u32, scale: f32) -> Option<Self> { Some(Self { px: RefCell::new(Pixmap::new(w, h)?), scale, clips: Default::default() }) }
    pub fn pixels(&self) -> Ref<'_, [u8]> { Ref::map(self.px.borrow(), |p| p.data()) }
    pub fn size(&self) -> (u32, u32) { let p = self.px.borrow(); (p.width(), p.height()) }

    pub fn save(&self, file: &std::path::Path) -> std::io::Result<()> {
        let mut p = self.px.borrow().clone();
        for q in p.data_mut().chunks_exact_mut(4) { q.swap(0, 2) }
        std::fs::write(file, p.encode_png().map_err(std::io::Error::other)?)
    }

    /// Runs a drawing step with a mask if `bounds` crosses the edge of the clip, or not at all if it lies outside.
    fn masked(&self, bounds: Rect, f: impl FnOnce(&mut Pixmap, Transform, Option<&Mask>)) {
        let mut px = self.px.borrow_mut();
        let t = Transform::from_scale(self.scale, self.scale);
        let mut clips = self.clips.borrow_mut();
        let Some(c) = clips.last_mut() else { return f(&mut px, t, None) };
        let seen = bounds.cut(&c.r);
        if seen.w <= 0.0 || seen.h <= 0.0 { return }
        if let Some(m) = &c.round { return f(&mut px, t, Some(m)) }
        if (seen.w - bounds.w).abs() < 0.01 && (seen.h - bounds.h).abs() < 0.01 { return f(&mut px, t, None) }
        if c.mask.is_none() {
            c.mask = Mask::new(px.width(), px.height());
            if let (Some(m), Some(p)) = (&mut c.mask, round_path(c.r, 0.0)) { m.fill_path(&p, FillRule::Winding, true, t) }
        }
        f(&mut px, t, c.mask.as_ref())
    }

    pub fn fill(&self, r: Rect, radius: f32, c: u32) {
        if c >> 24 == 0 { return }
        // A plain rectangle can simply be cut to size.
        let cut = self.clips.borrow().last().filter(|k| k.round.is_none()).map(|k| r.cut(&k.r));
        if let (true, Some(r)) = (radius <= 0.0, cut) { if let Some(p) = round_path(r, 0.0) { self.px.borrow_mut().fill_path(&p, &paint(c), FillRule::Winding, Transform::from_scale(self.scale, self.scale), None); } return }
        let Some(p) = round_path(r, radius) else { return };
        self.masked(r, |px, t, m| px.fill_path(&p, &paint(c), FillRule::Winding, t, m));
    }

    pub fn outline(&self, r: Rect, radius: f32, width: f32, c: u32) {
        let h = width / 2.0;
        let Some(p) = round_path(rect(r.x + h, r.y + h, r.w - width, r.h - width), radius) else { return };
        self.masked(r, |px, t, m| px.stroke_path(&p, &paint(c), &Stroke { width, ..Default::default() }, t, m));
    }

    fn strokes(&self, p: &Path, width: f32, round: bool, c: u32) {
        let b = p.bounds();
        let cap = if round { LineCap::Round } else { LineCap::Butt };
        let join = if round { LineJoin::Round } else { LineJoin::Miter };
        let around = rect(b.left() - width, b.top() - width, b.width() + 2.0 * width, b.height() + 2.0 * width);
        self.masked(around, |px, t, m| px.stroke_path(p, &paint(c), &Stroke { width, line_cap: cap, line_join: join, ..Default::default() }, t, m));
    }

    pub fn line(&self, a: (f32, f32), b: (f32, f32), width: f32, c: u32) {
        let mut p = PathBuilder::new();
        p.move_to(a.0, a.1);
        p.line_to(b.0, b.1);
        if let Some(p) = p.finish() { self.strokes(&p, width, false, c) }
    }

    pub fn area(&self, _: &Shared, pts: &[(f32, f32)], c: u32) -> Result<(), ()> {
        let Some((first, rest)) = pts.split_first() else { return Ok(()) };
        let mut p = PathBuilder::new();
        p.move_to(first.0, first.1);
        for q in rest { p.line_to(q.0, q.1) }
        p.close();
        let p = p.finish().ok_or(())?;
        let b = p.bounds();
        self.masked(rect(b.left(), b.top(), b.width(), b.height()), |px, t, m| px.fill_path(&p, &paint(c), FillRule::Winding, t, m));
        Ok(())
    }

    pub fn clip(&self, r: Rect) {
        let mut c = self.clips.borrow_mut();
        let k = match c.last() { Some(l) => Clip { r: r.cut(&l.r), round: l.round.clone(), mask: None }, None => Clip { r, round: None, mask: None } };
        c.push(k);
    }
    /// Like `clip`, with round corners. Only undo it if this returned true.
    pub fn clip_round(&self, _: &Shared, r: Rect, radius: f32) -> bool {
        let Some(p) = round_path(r, radius) else { return false };
        let (w, h) = self.size();
        let Some(mut m) = Mask::new(w, h) else { return false };
        m.fill_path(&p, FillRule::Winding, true, Transform::from_scale(self.scale, self.scale));
        let mut c = self.clips.borrow_mut();
        let r = match c.last() { Some(l) => r.cut(&l.r), None => r };
        c.push(Clip { r, round: Some(m), mask: None });
        true
    }
    pub fn unclip_round(&self) { self.unclip() }
    pub fn unclip(&self) { self.clips.borrow_mut().pop(); }

    fn glyphs(&self, s: &Shared, l: &Laid, x: f32, y: f32, c: u32, within: Option<Rect>) {
        let mut px = self.px.borrow_mut();
        let (w, h) = (px.width() as i32, px.height() as i32);
        let clips = self.clips.borrow();
        let top = clips.last();
        let area = match (top, within) { (Some(k), Some(r)) => r.cut(&k.r), (Some(k), None) => k.r, (None, Some(r)) => r, _ => rect(0.0, 0.0, w as f32, h as f32) };
        let (l0, t0) = (((area.x * self.scale).round() as i32).max(0), ((area.y * self.scale).round() as i32).max(0));
        let (r0, b0) = ((((area.x + area.w) * self.scale).round() as i32).min(w), (((area.y + area.h) * self.scale).round() as i32).min(h));
        let mask = top.and_then(|k| k.round.as_ref()).map(|m| m.data());
        let (ox, oy) = ((x * self.scale).round() as i32, (y * self.scale).round() as i32);
        let ink = [c & 255, (c >> 8) & 255, (c >> 16) & 255, 255];
        let alpha = c >> 24;
        let (mut fonts, mut shapes) = (s.fonts.borrow_mut(), s.shapes.borrow_mut());
        let data = px.data_mut();
        for g in &l.glyphs {
            let Some(i) = shapes.get_image(&mut fonts, g.cache_key) else { continue };
            let (gx, gy, gw) = (ox + g.x + i.placement.left, oy + g.y - i.placement.top, i.placement.width as i32);
            for row in (t0 - gy).max(0)..(b0 - gy).min(i.placement.height as i32) {
                for col in (l0 - gx).max(0)..(r0 - gx).min(gw) {
                    let (n, at) = ((row * gw + col) as usize, ((gy + row) * w + gx + col) as usize);
                    let seen = mask.map_or(255, |m| m[at] as u32);
                    // Coloured glyphs, like flags in a network's name, bring their own colours.
                    let (src, a) = match i.content {
                        SwashContent::Color => { let q = &i.data[n * 4..n * 4 + 4]; ([q[2] as u32, q[1] as u32, q[0] as u32, 255], q[3] as u32 * seen / 255) }
                        _ => (ink, i.data[n] as u32 * alpha / 255 * seen / 255),
                    };
                    if a == 0 { continue }
                    for (d, v) in data[at * 4..at * 4 + 4].iter_mut().zip(src) { *d = ((v * a + *d as u32 * (255 - a) + 127) / 255) as u8 }
                }
            }
        }
    }

    /// One line, cut with "..." if it is wider than `w`. Returns the drawn width.
    pub fn text(&self, s: &Shared, t: &str, x: f32, y: f32, w: f32, f: Font, c: u32, a: Align) -> f32 {
        let size = f.size as f32 / 10.0;
        let place = |used: f32| x + match a { Align::Left => 0.0, Align::Center => (w - used) / 2.0, Align::Right => w - used };
        if f.family == 2 { for k in t.chars() { self.symbol(k, rect(place(size), y, size, size), c) } return size }
        if t.is_empty() { return 0.0 }
        let l = s.layout(t, f, w, self.scale, false);
        let used = l.width.min(w.max(0.0));
        self.glyphs(s, &l, place(used), y, c, Some(rect(x - 2.0, y - 4.0, w + 4.0, l.height + 8.0)));
        used
    }

    /// Wrapped text. Returns its height.
    pub fn wrap(&self, s: &Shared, t: &str, x: f32, y: f32, w: f32, f: Font, c: u32) -> f32 {
        let l = s.layout(t, f, w, self.scale, true);
        self.glyphs(s, &l, x, y, c, None);
        l.height
    }

    pub fn icon(&self, px: &Arc<Vec<u8>>, r: Rect) {
        let n = crate::data::ICON;
        let Some(i) = PixmapRef::from_bytes(px, n, n) else { return };
        let k = r.w / n as f32;
        let p = PixmapPaint { quality: FilterQuality::Bicubic, ..Default::default() };
        self.masked(r, |out, t, m| out.draw_pixmap(0, 0, i, &p, t.pre_translate(r.x, r.y).pre_scale(k, k), m));
    }

    /// Small line drawings in place of the icon font that only Windows has.
    fn symbol(&self, c: char, r: Rect, ink: u32) {
        let mut p = PathBuilder::new();
        let at = |x: f32, y: f32| (r.x + x * r.w, r.y + y * r.h);
        let mut poly = |pts: &[(f32, f32)], close: bool| {
            for (i, q) in pts.iter().enumerate() { let q = at(q.0, q.1); if i == 0 { p.move_to(q.0, q.1) } else { p.line_to(q.0, q.1) } }
            if close { p.close() }
        };
        match c {
            '\u{e711}' | '\u{e8bb}' => { poly(&[(0.05, 0.05), (0.95, 0.95)], false); poly(&[(0.95, 0.05), (0.05, 0.95)], false) }
            '\u{e921}' => poly(&[(0.05, 0.5), (0.95, 0.5)], false),
            '\u{e922}' => poly(&[(0.05, 0.05), (0.95, 0.05), (0.95, 0.95), (0.05, 0.95)], true),
            '\u{e923}' => { poly(&[(0.05, 0.25), (0.75, 0.25), (0.75, 0.95), (0.05, 0.95)], true); poly(&[(0.25, 0.25), (0.25, 0.05), (0.95, 0.05), (0.95, 0.75), (0.75, 0.75)], false) }
            '\u{e76b}' => poly(&[(0.65, 0.12), (0.28, 0.5), (0.65, 0.88)], false),
            '\u{e76c}' => poly(&[(0.35, 0.12), (0.72, 0.5), (0.35, 0.88)], false),
            '\u{e80f}' => { poly(&[(0.12, 0.45), (0.5, 0.08), (0.88, 0.45), (0.88, 0.94), (0.62, 0.94), (0.62, 0.62), (0.38, 0.62), (0.38, 0.94), (0.12, 0.94)], true) }
            '\u{e9d2}' => { poly(&[(0.06, 0.06), (0.06, 0.94), (0.96, 0.94)], false); poly(&[(0.06, 0.62), (0.32, 0.36), (0.56, 0.56), (0.94, 0.22)], false) }
            '\u{e721}' | '\u{e713}' | '\u{e72e}' => {}
            _ => return,
        }
        let circle = |p: &mut PathBuilder, x: f32, y: f32, q: f32| { let m = at(x, y); p.push_circle(m.0, m.1, q * r.w) };
        match c {
            '\u{e721}' => { circle(&mut p, 0.6, 0.4, 0.33); let (a, b) = (at(0.36, 0.64), at(0.06, 0.94)); p.move_to(a.0, a.1); p.line_to(b.0, b.1) }
            '\u{e713}' => {
                circle(&mut p, 0.5, 0.5, 0.17);
                // Eight teeth around the edge.
                for i in 0..32 {
                    let q = if i % 4 < 2 { 0.48 } else { 0.36 };
                    let k = (i as f32 + if i % 2 == 0 { 0.15 } else { -0.15 }) / 32.0 * std::f32::consts::TAU;
                    let m = at(0.5 + q * k.cos(), 0.5 + q * k.sin());
                    if i == 0 { p.move_to(m.0, m.1) } else { p.line_to(m.0, m.1) }
                }
                p.close();
            }
            '\u{e72e}' => {
                let b = at(0.18, 0.45);
                if let Some(q) = tiny_skia::Rect::from_xywh(b.0, b.1, 0.64 * r.w, 0.48 * r.h) { p.push_rect(q) }
                let (a, k1, k2, d) = (at(0.3, 0.45), at(0.3, 0.0), at(0.7, 0.0), at(0.7, 0.45));
                p.move_to(a.0, a.1);
                p.cubic_to(k1.0, k1.1, k2.0, k2.1, d.0, d.1);
            }
            _ => {}
        }
        if let Some(p) = p.finish() { self.strokes(&p, (r.w / 14.0).clamp(1.0, 1.4), true, ink) }
    }
}
