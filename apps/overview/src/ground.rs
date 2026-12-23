//! What is behind the windows: the user's wallpaper under a shade, blurred where the
//! compositor has a GPU and the theme blurs, sharp elsewhere.
//!
//! It is made once for a wallpaper, a screen size and a shade, on a thread (reading a
//! large picture takes a tenth of a second), and kept in `~/.cache/lite/overview`: an
//! opening reads the pixels as they are, and nothing of it stays in memory while the
//! overview is closed.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

use lite_core::wallpaper;
use lite_ui::glass;
use lite_ui::tiny_skia::{Color, Pixmap};

/// A blurred wallpaper is made this many times smaller than the screen's logical
/// pixels: the compositor enlarges it, and nothing of it is lost.
const SHRINK: f32 = 4.0;
/// How far it is blurred, logical pixels.
const SIGMA: f32 = 26.0;
/// The width of the sharp small copy, for the miniatures (each takes its own size
/// from it).
const SMALL: u32 = 480;

/// What the ground depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub wallpaper: usize,
    /// The output, logical pixels, and its scale.
    pub screen: (u32, u32),
    pub scale: f32,
    /// How much of it the bar takes, at the top.
    pub top: u32,
    pub blur: bool,
    pub shade: Color,
}

#[derive(Clone)]
pub struct Ground {
    /// The whole surface: of its size in device pixels when sharp, else small.
    pub large: Pixmap,
    /// The wallpaper as it is, of the screen's shape.
    pub small: Pixmap,
}

impl Look {
    /// The size of the large picture and how many of its rows the bar hides above it.
    fn size(&self) -> (u32, u32, u32) {
        let k = if self.blur { 1.0 / SHRINK } else { self.scale };
        let px = |v: u32| (v as f32 * k).round().max(1.0) as u32;
        let (h, top) = (px(self.screen.1), if self.top == 0 { 0 } else { px(self.top) });
        (px(self.screen.0), h.saturating_sub(top).max(1), top)
    }

    fn small_size(&self) -> (u32, u32) {
        let w = SMALL.min(self.screen.0.max(1));
        (w, (w as f32 * self.screen.1 as f32 / self.screen.0.max(1) as f32).round().max(1.0) as u32)
    }

    /// The first line of its file.
    fn head(&self) -> String {
        let c = self.shade.to_color_u8();
        let (w, h, top) = self.size();
        let (sw, sh) = self.small_size();
        format!("lite-ground 1 {} {w}x{h}+{top} {sw}x{sh} {} {:02x}{:02x}{:02x}{:02x}\n", self.wallpaper, if self.blur { "blur" } else { "sharp" }, c.red(), c.green(), c.blue(), c.alpha())
    }

    fn file(&self) -> PathBuf {
        let dir = std::env::var("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".cache"));
        // One for each size: two screens do not throw out each other's.
        dir.join("lite/overview").join(format!("ground-{}x{}", self.screen.0, self.screen.1))
    }

    fn load(&self) -> Option<Ground> {
        let mut f = std::fs::File::open(self.file()).ok()?;
        let want = self.head();
        let mut head = vec![0u8; want.len()];
        f.read_exact(&mut head).ok()?;
        if head != want.as_bytes() {
            return None;
        }
        let (w, h, _) = self.size();
        let (sw, sh) = self.small_size();
        let (mut large, mut small) = (Pixmap::new(w, h)?, Pixmap::new(sw, sh)?);
        f.read_exact(large.data_mut()).ok()?;
        f.read_exact(small.data_mut()).ok()?;
        Some(Ground { large, small })
    }

    fn save(&self, g: &Ground) -> std::io::Result<()> {
        let path = self.file();
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        // Whole or not at all: another copy may be reading it.
        let new = path.with_extension(format!("{}", std::process::id()));
        let mut f = std::fs::File::create(&new)?;
        f.write_all(self.head().as_bytes())?;
        f.write_all(g.large.data())?;
        f.write_all(g.small.data())?;
        std::fs::rename(&new, &path)
    }

    fn make(&self) -> Option<Ground> {
        let (w, h, top) = self.size();
        let mut full = Pixmap::new(w, h + top)?;
        wallpaper::paint(&mut full, self.wallpaper, !self.blur);
        let (sw, sh) = self.small_size();
        let mut small = Pixmap::new(sw, sh)?;
        if self.blur {
            // Twice the size, then halved: a photo read at once at this size would
            // sparkle.
            let mut twice = Pixmap::new(sw * 2, sh * 2)?;
            wallpaper::paint(&mut twice, self.wallpaper, false);
            shrink(&twice, &mut small);
            glass::blur(&mut full, SIGMA / SHRINK);
        } else {
            shrink(&full, &mut small);
        }
        let mut large = Pixmap::new(w, h)?;
        let row = w as usize * 4;
        large.data_mut().copy_from_slice(&full.data()[top as usize * row..]);
        let mut c = self.shade;
        c.set_alpha(c.alpha() * share(light(&small)));
        shade(large.data_mut(), c);
        Some(Ground { large, small })
    }
}

/// How light a picture is, 0 to 1.
fn light(p: &Pixmap) -> f32 {
    let sum: u64 = p.data().chunks_exact(4).map(|p| (p[0] as u64 * 3 + p[1] as u64 * 6 + p[2] as u64) / 10).sum();
    sum as f32 / 255.0 / (p.data().len() / 4).max(1) as f32
}

/// How much of the shade a picture as light as `l` needs: a dark one is seen with a
/// part of it, and white text on it still reads.
fn share(l: f32) -> f32 {
    (0.3 + l * 2.0).min(1.0)
}

/// Lays `c` over opaque pixels.
fn shade(data: &mut [u8], c: Color) {
    let p = c.to_color_u8();
    let a = p.alpha() as u32;
    let add = [p.red(), p.green(), p.blue()].map(|v| v as u32 * a + 127);
    let keep = 255 - a;
    for px in data.chunks_exact_mut(4) {
        for (v, add) in px.iter_mut().zip(add) {
            *v = ((*v as u32 * keep + add) / 255) as u8;
        }
    }
}

/// `src` made as small as `to`, each pixel the mean of what it stands for.
pub fn shrink(src: &Pixmap, to: &mut Pixmap) {
    let (w, h) = (to.width(), to.height());
    let (sw, sh) = (src.width(), src.height());
    let from = src.data();
    let at = |i: u32, n: u32, len: u32| ((i as u64 * len as u64 / n as u64) as u32, (((i as u64 + 1) * len as u64).div_ceil(n as u64) as u32).min(len));
    let cols: Vec<(u32, u32)> = (0..w).map(|x| at(x, w, sw)).collect();
    for (y, line) in to.data_mut().chunks_exact_mut(w as usize * 4).enumerate() {
        let (y0, y1) = at(y as u32, h, sh);
        for (px, &(x0, x1)) in line.chunks_exact_mut(4).zip(&cols) {
            let mut sum = [0u32; 4];
            for sy in y0..y1 {
                let row = &from[(sy as usize * sw as usize + x0 as usize) * 4..][..(x1 - x0) as usize * 4];
                for p in row.chunks_exact(4) {
                    for (s, v) in sum.iter_mut().zip(p) {
                        *s += *v as u32;
                    }
                }
            }
            let n = ((x1 - x0) * (y1 - y0)).max(1);
            for (v, s) in px.iter_mut().zip(sum) {
                *v = (s / n) as u8;
            }
        }
    }
}

/// The ground for `look`: from its file, else made on a thread and sent when it is
/// done.
pub fn get(look: Look) -> Receiver<Ground> {
    let (tx, rx) = channel();
    if let Some(g) = look.load() {
        let _ = tx.send(g);
        return rx;
    }
    std::thread::spawn(move || {
        if let Some(g) = look.make() {
            // Shown first: a slow disk holds nothing up.
            let _ = tx.send(g.clone());
            let _ = look.save(&g);
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(blur: bool) -> Look {
        Look { wallpaper: 0, screen: (1024, 600), scale: 1.0, top: 30, blur, shade: Color::from_rgba8(10, 20, 30, 128) }
    }

    #[test]
    fn sharp_at_the_screens_size_and_blurred_small() {
        assert_eq!(look(false).size(), (1024, 570, 30));
        assert_eq!(Look { scale: 1.5, ..look(false) }.size(), (1536, 855, 45));
        assert_eq!(look(true).size().0, 256);
        assert_eq!(look(true).small_size(), (480, 281));
        let g = look(true).make().unwrap();
        assert!(g.large.data().chunks_exact(4).all(|p| p[3] == 255));
        assert_ne!(look(true).head(), look(false).head());
    }

    #[test]
    fn dark_pictures_are_shaded_less() {
        let mut p = Pixmap::new(3, 3).unwrap();
        p.fill(Color::WHITE);
        assert!(light(&p) > 0.99 && share(light(&p)) == 1.0);
        p.fill(Color::BLACK);
        assert_eq!(share(light(&p)), 0.3);
    }

    #[test]
    fn shade_and_shrink() {
        let mut p = Pixmap::new(4, 2).unwrap();
        for (i, px) in p.data_mut().chunks_exact_mut(4).enumerate() {
            px.copy_from_slice(&if i % 4 < 2 { [100, 0, 0, 255] } else { [0, 200, 0, 255] });
        }
        let mut s = Pixmap::new(2, 1).unwrap();
        shrink(&p, &mut s);
        assert_eq!(s.data(), [100, 0, 0, 255, 0, 200, 0, 255]);
        shade(s.data_mut(), Color::from_rgba8(255, 255, 255, 255));
        assert_eq!(s.data(), [255; 8]);
        shade(p.data_mut(), Color::from_rgba8(0, 0, 0, 0));
        assert_eq!(p.data()[0], 100);
    }
}
