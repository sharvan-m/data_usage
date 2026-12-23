//! What every screen is drawn with. Windows and Linux each have their own way of getting it on screen.
#[cfg(all(windows, not(soft)))]
mod d2d;
#[cfg(all(windows, not(soft)))]
pub use d2d::{Gfx, Shared};
/// Also builds on Windows with `--cfg soft`, to look at the Linux drawing there.
#[cfg(any(target_os = "linux", soft))]
mod soft;
#[cfg(any(target_os = "linux", soft))]
pub use soft::{Gfx, Shared};

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect { Rect { x, y, w, h } }

impl Rect {
    pub fn has(&self, p: (f32, f32)) -> bool { p.0 >= self.x && p.0 < self.x + self.w && p.1 >= self.y && p.1 < self.y + self.h }
    pub fn cut(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        rect(x, y, ((self.x + self.w).min(o.x + o.w) - x).max(0.0), ((self.y + self.h).min(o.y + o.h) - y).max(0.0))
    }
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
