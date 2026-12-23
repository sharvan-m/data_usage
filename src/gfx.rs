//! Thin drawing helpers over Direct2D and DirectWrite.
use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use windows::core::{w, Interface, Result, HSTRING};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Imaging::*;
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect { Rect { x, y, w, h } }

impl Rect {
    pub fn has(&self, p: (f32, f32)) -> bool { p.0 >= self.x && p.0 < self.x + self.w && p.1 >= self.y && p.1 < self.y + self.h }
    pub fn cut(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        rect(x, y, ((self.x + self.w).min(o.x + o.w) - x).max(0.0), ((self.y + self.h).min(o.y + o.h) - y).max(0.0))
    }
    fn d2d(&self) -> D2D_RECT_F { D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h } }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align { Left, Center, Right }

/// Size in tenths, bold, and which font family to use.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Font { size: u32, bold: bool, family: u8 }
pub const fn text(size: u32) -> Font { Font { size: size * 10, bold: false, family: 0 } }
pub const fn bold(size: u32) -> Font { Font { size: size * 10, bold: true, family: 0 } }
pub const fn title(size: u32) -> Font { Font { size: size * 10, bold: true, family: 1 } }
pub const fn symbol(size: u32) -> Font { Font { size: size * 10, bold: false, family: 2 } }

pub struct Shared {
    pub d2d: ID2D1Factory,
    dw: IDWriteFactory,
    formats: RefCell<HashMap<Font, IDWriteTextFormat>>,
    families: [HSTRING; 3],
    /// Text already laid out, as most of it is the same in the next picture.
    laid: RefCell<HashMap<(String, Font, u32, bool), (IDWriteTextLayout, DWRITE_TEXT_METRICS)>>,
}

impl Shared {
    pub fn new() -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut fonts = None;
            dw.GetSystemFontCollection(&mut fonts, false)?;
            let first = |names: &[&str]| {
                for n in names {
                    let (mut i, mut found) = (0, false.into());
                    if let Some(f) = &fonts { let _ = f.FindFamilyName(&HSTRING::from(*n), &mut i, &mut found); }
                    if found.as_bool() { return HSTRING::from(*n) }
                }
                HSTRING::from("Segoe UI")
            };
            let families = [first(&["Segoe UI Variable Text"]), first(&["Segoe UI Variable Display"]), first(&["Segoe Fluent Icons", "Segoe MDL2 Assets"])];
            Ok(Self { d2d, dw, formats: Default::default(), families, laid: Default::default() })
        }
    }

    fn format(&self, f: Font) -> Result<IDWriteTextFormat> {
        if let Some(x) = self.formats.borrow().get(&f) { return Ok(x.clone()) }
        let weight = if f.bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let x = unsafe { self.dw.CreateTextFormat(&self.families[f.family as usize], None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, f.size as f32 / 10.0, w!("en-us"))? };
        self.formats.borrow_mut().insert(f, x.clone());
        Ok(x)
    }

    fn layout(&self, s: &str, f: Font, width: f32, wrap: bool) -> Result<(IDWriteTextLayout, DWRITE_TEXT_METRICS)> {
        let key = (s.to_string(), f, width.to_bits(), wrap);
        if let Some(x) = self.laid.borrow().get(&key) { return Ok(x.clone()) }
        let chars: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let fmt = self.format(f)?;
            let l = self.dw.CreateTextLayout(&chars, &fmt, width.max(0.0), 10000.0)?;
            if !wrap {
                l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let dots = self.dw.CreateEllipsisTrimmingSign(&fmt)?;
                l.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &dots)?;
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            l.GetMetrics(&mut m)?;
            let mut all = self.laid.borrow_mut();
            if all.len() >= 400 { all.clear() }
            all.insert(key, (l.clone(), m));
            Ok((l, m))
        }
    }

    pub fn wrapped_height(&self, s: &str, f: Font, width: f32) -> f32 { self.layout(s, f, width, true).map_or(0.0, |l| l.1.height) }

    fn props() -> D2D1_RENDER_TARGET_PROPERTIES {
        D2D1_RENDER_TARGET_PROPERTIES {
            // Software drawing: loading a graphics driver would cost far more memory than this window needs.
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0, dpiY: 96.0,
            ..Default::default()
        }
    }

    pub fn window(&self, hwnd: HWND, w: u32, h: u32) -> Result<(ID2D1HwndRenderTarget, Gfx)> {
        unsafe {
            let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd, pixelSize: D2D_SIZE_U { width: w, height: h }, presentOptions: D2D1_PRESENT_OPTIONS_RETAIN_CONTENTS };
            let t = self.d2d.CreateHwndRenderTarget(&Self::props(), &hp)?;
            let g = Gfx::new(t.cast()?)?;
            Ok((t, g))
        }
    }

    pub fn image(&self, bmp: &IWICBitmap) -> Result<Gfx> { unsafe { Gfx::new(self.d2d.CreateWicBitmapRenderTarget(bmp, &Self::props())?) } }
}

pub struct Gfx {
    pub rt: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    icons: RefCell<HashMap<usize, (Arc<Vec<u8>>, ID2D1Bitmap)>>,
}

impl Gfx {
    fn new(rt: ID2D1RenderTarget) -> Result<Self> {
        let brush = unsafe { rt.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)? };
        Ok(Self { rt, brush, icons: Default::default() })
    }

    /// Colours are 0xAARRGGBB.
    fn ink(&self, c: u32) -> &ID2D1SolidColorBrush {
        let f = |s: u32| ((c >> s) & 255) as f32 / 255.0;
        unsafe { self.brush.SetColor(&D2D1_COLOR_F { r: f(16), g: f(8), b: f(0), a: f(24) }) };
        &self.brush
    }

    pub fn fill(&self, r: Rect, radius: f32, c: u32) {
        unsafe {
            if radius <= 0.0 { self.rt.FillRectangle(&r.d2d(), self.ink(c)) }
            else { self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, self.ink(c)) }
        }
    }

    pub fn outline(&self, r: Rect, radius: f32, width: f32, c: u32) {
        let h = width / 2.0;
        let i = rect(r.x + h, r.y + h, r.w - width, r.h - width);
        unsafe { self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: i.d2d(), radiusX: radius, radiusY: radius }, self.ink(c), width, None) }
    }

    pub fn line(&self, a: (f32, f32), b: (f32, f32), width: f32, c: u32) {
        unsafe { self.rt.DrawLine(Vector2 { x: a.0, y: a.1 }, Vector2 { x: b.0, y: b.1 }, self.ink(c), width, None) }
    }

    pub fn area(&self, s: &Shared, pts: &[(f32, f32)], c: u32) -> Result<()> {
        let Some((first, rest)) = pts.split_first() else { return Ok(()) };
        unsafe {
            let g = s.d2d.CreatePathGeometry()?;
            let k = g.Open()?;
            k.BeginFigure(Vector2 { x: first.0, y: first.1 }, D2D1_FIGURE_BEGIN_FILLED);
            for p in rest { k.AddLine(Vector2 { x: p.0, y: p.1 }) }
            k.EndFigure(D2D1_FIGURE_END_CLOSED);
            k.Close()?;
            self.rt.FillGeometry(&g, self.ink(c), None);
        }
        Ok(())
    }

    pub fn clip(&self, r: Rect) { unsafe { self.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) } }
    /// Like `clip`, with round corners. Only undo it if this returned true.
    pub fn clip_round(&self, s: &Shared, r: Rect, radius: f32) -> bool {
        unsafe {
            let Ok(shape) = s.d2d.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }) else { return false };
            let mut p = D2D1_LAYER_PARAMETERS { contentBounds: r.d2d(), geometricMask: ManuallyDrop::new(shape.cast().ok()), maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, maskTransform: Matrix3x2::identity(), opacity: 1.0, opacityBrush: ManuallyDrop::new(None), layerOptions: D2D1_LAYER_OPTIONS_NONE };
            self.rt.PushLayer(&p, None);
            ManuallyDrop::drop(&mut p.geometricMask);
        }
        true
    }
    pub fn unclip_round(&self) { unsafe { self.rt.PopLayer() } }
    pub fn unclip(&self) { unsafe { self.rt.PopAxisAlignedClip() } }

    /// One line, cut with "..." if it is wider than `w`. Returns the drawn width.
    pub fn text(&self, s: &Shared, t: &str, x: f32, y: f32, w: f32, f: Font, c: u32, a: Align) -> f32 {
        let Ok((l, m)) = s.layout(t, f, w, false) else { return 0.0 };
        let used = m.widthIncludingTrailingWhitespace.min(w);
        let dx = match a { Align::Left => 0.0, Align::Center => (w - used) / 2.0, Align::Right => w - used };
        unsafe { self.rt.DrawTextLayout(Vector2 { x: x + dx, y: y }, &l, self.ink(c), D2D1_DRAW_TEXT_OPTIONS_CLIP) };
        used
    }

    /// Wrapped text. Returns its height.
    pub fn wrap(&self, s: &Shared, t: &str, x: f32, y: f32, w: f32, f: Font, c: u32) -> f32 {
        let Ok((l, m)) = s.layout(t, f, w, true) else { return 0.0 };
        unsafe { self.rt.DrawTextLayout(Vector2 { x: x, y: y }, &l, self.ink(c), D2D1_DRAW_TEXT_OPTIONS_NONE) };
        m.height
    }

    pub fn icon(&self, px: &Arc<Vec<u8>>, r: Rect) {
        let key = Arc::as_ptr(px) as usize;
        let mut map = self.icons.borrow_mut();
        if !map.contains_key(&key) {
            let n = crate::data::ICON;
            let p = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 };
            if let Ok(b) = unsafe { self.rt.CreateBitmap(D2D_SIZE_U { width: n, height: n }, Some(px.as_ptr() as _), n * 4, &p) } { map.insert(key, (px.clone(), b)); }
        }
        if let Some((_, b)) = map.get(&key) { unsafe { self.rt.DrawBitmap(b, Some(&r.d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) } }
    }
}
