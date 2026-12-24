//! A picture as the ground of a card: a cover, a photo or an article's picture that
//! fades into a color taken from it, with the text on that color.
//!
//! [`Backdrops`] makes them off the UI thread, once per picture, size and theme, and
//! keeps one per card: the memory is what the cards show, never more. While another
//! one is made (the card was resized, the song changed) the last one stays,
//! stretched, so a card never falls back to its empty look in between.
//!
//! ```ignore
//! // in the app: backs: Backdrops, its fd in App::fds, take() in fd_ready
//! let radius = lw::paint_shell(cv, card);
//! let picture = cover.as_ref().map(|path| (path.as_str(), || Box::new(move |w, h| load(&path, w, h)) as Load));
//! let (tones, _) = self.backs.paint(cv, slot, card, radius, Fade::Right { picture: 260.0, text: 176.0 }, picture, widget::tint());
//! text.draw(cv, title, x, y, 20.0, Weight::Medium, tones.text);
//! ```
//!
//! The colors ([`Tones`]) are those of the picture's hue: dark with light text in a
//! dark theme, light with dark text in a light one. The fade is as strong under the
//! text as it has to be for this very picture: the smallest veil with which the
//! faintest text keeps 4.5:1 over its brightest (or darkest) pixel. In a transparent
//! theme the plain part lets the desktop through a little, as far as that allows.
//!
//! The picture of a page's head ([`crate::head`]) is made here too
//! ([`Backdrops::head`]), and the tint it gives its window ([`Backdrops::tint`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use resvg::tiny_skia::{Color, Pixmap, PixmapPaint};

use crate::canvas::{fill_rrect, round_corners, Canvas};
use crate::color::{contrast, from_hsv, luminance, mix, over, readable, rgba, to_hsv};
use crate::geom::R;
use crate::imageview::{self, Quality};
use crate::theme;

/// Contrast the faintest text on a backdrop keeps.
pub const MIN_CONTRAST: f32 = 4.5;
/// The most the plain part lets through in a transparent theme.
const VEIL_MIN: f32 = 0.84;
/// Pixels looked at for the dominant color.
const SAMPLES: usize = 4096;

/// What of the theme a backdrop depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Light text on dark cards.
    pub dark: bool,
    /// Opacity of the plain part.
    pub veil: f32,
    /// Plain greys were chosen: the card's colors. The picture ends where the text begins,
    /// uncolored and without going over.
    pub grey: Option<Tones>,
}

impl Look {
    /// The current theme's, from `widget.background` (else the panel's color).
    pub fn current() -> Look {
        let th = theme::current();
        let bg = th.color(if theme::entry("widget.background").is_some() { "widget.background" } else { "palette.panel" });
        Look { dark: luminance(th.color("palette.text")) > luminance(over(th.color("palette.panel"), bg)), veil: bg.alpha().clamp(VEIL_MIN, 1.0), grey: (th.content_color() <= 0.0).then(|| Tones { ground: th.color("palette.tone"), ..Tones::plain() }) }
    }
}

/// The colors of a card, made from one hue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tones {
    /// Under the text.
    pub ground: Color,
    pub text: Color,
    /// Second lines: at least [`MIN_CONTRAST`] on the ground.
    pub muted: Color,
    /// The hue itself, for a progress line or a button, and what is drawn on it.
    pub accent: Color,
    pub on_accent: Color,
}

impl Tones {
    /// The colors of a card in the hue of `c`.
    pub fn of(c: Color, dark: bool) -> Tones {
        let (h, s, _) = to_hsv(c);
        // Strong hues are toned down; a grey stays grey.
        let ground = if dark {
            let s = (s * 0.85).min(0.7);
            (0..20).map(|i| from_hsv(h, s, 0.34 - 0.012 * i as f32, 1.0)).find(|g| contrast(Color::WHITE, *g) >= 11.0).unwrap_or(from_hsv(h, s, 0.1, 1.0))
        } else {
            from_hsv(h, (s * 0.3).min(0.2), 0.965, 1.0)
        };
        let text = if dark { mix(Color::WHITE, ground, 0.03) } else { from_hsv(h, (s * 0.6).min(0.5), 0.13, 1.0) };
        let muted = readable(mix(text, ground, 0.3), ground, 6.0);
        let accent = readable(if dark { from_hsv(h, (s * 0.7).min(0.6), 0.96, 1.0) } else { from_hsv(h, s.min(0.8), 0.6, 1.0) }, ground, 4.5);
        let on_accent = if dark { from_hsv(h, (s * 0.8).min(0.7), 0.13, 1.0) } else { Color::WHITE };
        Tones { ground, text, muted, accent, on_accent: readable(on_accent, accent, 4.5) }
    }

    /// The theme's own colors, for a card without a picture.
    pub fn plain() -> Tones {
        let th = theme::current();
        let c = |k: &str| th.color(k);
        Tones { ground: c("palette.panel"), text: c("palette.text"), muted: c("palette.muted"), accent: c("palette.accent"), on_accent: c("palette.on_accent") }
    }
}

/// Where the picture is and how it goes over to the plain color, in logical pixels
/// from the card's top left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fade {
    /// The picture is `picture` wide at the left and fades towards the right; text
    /// starts at `text`.
    Right { picture: f32, text: f32 },
    /// The picture is `picture` tall at the top and fades downwards; text starts at
    /// `text`.
    Down { picture: f32, text: f32 },
    /// The picture fills the card and stays as it is but for the veil that a line or
    /// two of text needs under them, from `text` down: a photo first of all.
    Under { text: f32 },
    /// The whole card, with no text on it.
    None,
    /// The head of a page ([`crate::head::Head::spec`]).
    Head(crate::head::HeadFade),
    /// A picture with its texts in the middle ([`crate::head::stage`]).
    Stage(crate::head::StageFade),
}

/// A backdrop's shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    pub w: f32,
    pub h: f32,
    /// The canvas's scale: it is made at the device's resolution.
    pub scale: f32,
    pub radius: f32,
    pub fade: Fade,
    pub look: Look,
}

impl Spec {
    /// The backdrop's size in device pixels.
    fn size(&self) -> (u32, u32) {
        ((self.w * self.scale).round().max(1.0) as u32, (self.h * self.scale).round().max(1.0) as u32)
    }

    /// The size the picture is wanted at, in device pixels: cut to these proportions.
    pub fn picture(&self) -> (u32, u32) {
        let (w, h) = self.size();
        let part = |v: f32, max: u32| ((v * self.scale).round().max(1.0) as u32).min(max);
        match self.fade {
            Fade::Right { picture, .. } => (part(picture, w), h),
            Fade::Down { picture, .. } => (w, part(picture, h)),
            Fade::Under { .. } | Fade::None | Fade::Head(_) | Fade::Stage(_) => (w, h),
        }
    }
}

/// A finished one.
pub struct Backdrop {
    pub pixmap: Pixmap,
    pub tones: Tones,
    /// Of a head: the tint of its picture.
    pub tint: Option<crate::tint::Tint>,
    /// Of a head: the inks of the small line over its title and of the line under it.
    pub inks: [Color; 2],
}

impl Backdrop {
    /// Paints it over `card`, stretched when it was made for another size.
    pub fn paint(&self, cv: &mut Canvas, card: R) {
        let dev = |v: f32| (v * cv.scale()).round() as i64;
        let exact = (self.pixmap.width() as i64 - dev(card.2)).abs() <= 1 && (self.pixmap.height() as i64 - dev(card.3)).abs() <= 1;
        if exact {
            cv.draw_device_pixmap(card.0, card.1, self.pixmap.as_ref(), &PixmapPaint::default());
        } else {
            imageview::paint_scaled(cv, self.pixmap.as_ref(), card, card, Quality::Best);
        }
    }
}

/// The color a picture is remembered by: the hue with the most saturated pixels,
/// else its average grey. Looks at a few thousand pixels.
pub fn dominant(pm: &Pixmap) -> Color {
    const BINS: usize = 24;
    let px = pm.data().as_chunks::<4>().0;
    // An odd step, so a picture's columns do not line up with it.
    let step = (px.len() / SAMPLES).max(1) | 1;
    let mut bins = [[0.0f32; 4]; BINS];
    let (mut all, mut n) = ([0.0f32; 3], 0.0f32);
    for p in px.iter().step_by(step) {
        if p[3] < 128 {
            continue;
        }
        let a = p[3] as f32;
        let (r, g, b) = (p[0] as f32 / a, p[1] as f32 / a, p[2] as f32 / a);
        for (s, v) in all.iter_mut().zip([r, g, b]) {
            *s += v;
        }
        n += 1.0;
        let max = r.max(g).max(b);
        let d = max - r.min(g).min(b);
        // Near black and near grey say nothing about the hue.
        if max < 0.12 || d < 0.08 {
            continue;
        }
        let (h, s, v) = to_hsv(rgba((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8, 1.0));
        let w = s * v;
        let bin = &mut bins[(h / 360.0 * BINS as f32) as usize % BINS];
        for (s, v) in bin.iter_mut().zip([r * w, g * w, b * w, w]) {
            *s += v;
        }
    }
    if n == 0.0 {
        return rgba(96, 96, 96, 1.0);
    }
    let of = |v: [f32; 3], k: f32| Color::from_rgba((v[0] / k).clamp(0.0, 1.0), (v[1] / k).clamp(0.0, 1.0), (v[2] / k).clamp(0.0, 1.0), 1.0).unwrap_or(Color::BLACK);
    // A hue spreads over its neighbours too.
    let around = |i: usize| bins[i][3] + 0.6 * (bins[(i + 1) % BINS][3] + bins[(i + BINS - 1) % BINS][3]);
    let best = (0..BINS).max_by(|&a, &b| around(a).total_cmp(&around(b))).unwrap_or(0);
    let b = bins[best];
    if around(best) < n * 0.03 {
        return of(all, n);
    }
    of([b[0], b[1], b[2]], b[3])
}

/// 0 to 1 between `a` and `b`, gently at both ends.
fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = if b > a { ((x - a) / (b - a)).clamp(0.0, 1.0) } else { (x >= b) as u8 as f32 };
    t * t * (3.0 - 2.0 * t)
}

/// The smallest share of the ground (0 to 1) over the picture's worst pixel in the
/// text's part with which the text can be read; and the ground's own opacity.
fn veil(pm: &Pixmap, from: usize, down: bool, t: &Tones, look: Look) -> (f32, f32) {
    let (w, light) = (pm.width() as usize, !look.dark);
    let (mut worst, mut at) = (if light { u32::MAX } else { 0 }, None);
    for (i, p) in pm.data().as_chunks::<4>().0.iter().enumerate() {
        if (if down { i / w } else { i % w }) < from {
            continue;
        }
        let l = p[0] as u32 * 54 + p[1] as u32 * 183 + p[2] as u32 * 19;
        if at.is_none() || (light && l < worst) || (!light && l > worst) {
            (worst, at) = (l, Some(*p));
        }
    }
    // What a transparent theme lets through at worst: a white or a black desktop.
    let behind = if light { Color::BLACK } else { Color::WHITE };
    let reads = |c: Color| contrast(t.muted, c) >= MIN_CONTRAST;
    let ground = |a: f32| mix(behind, t.ground, a);
    let opacity = (0..=20).map(|i| look.veil + (1.0 - look.veil) * i as f32 / 20.0).find(|a| reads(ground(*a))).unwrap_or(1.0);
    let Some(p) = at else { return (1.0, opacity) };
    let px = rgba(p[0], p[1], p[2], 1.0);
    let k = (0..=50).map(|i| i as f32 / 50.0).find(|&k| {
        // The pixel under a share `k` of the ground, over what shows through it.
        let a = 1.0 - (1.0 - opacity) * k;
        reads(mix(behind, mix(px, t.ground, k), a))
    });
    (k.unwrap_or(1.0), opacity)
}

/// Lays `picture` (of [`Spec::picture`]'s size) out as a backdrop.
pub fn compose(picture: &Pixmap, spec: &Spec) -> Option<Backdrop> {
    if let Fade::Head(f) = &spec.fade {
        return crate::head::compose(picture, spec, f);
    }
    if let Fade::Stage(f) = &spec.fade {
        return crate::head::compose_stage(picture, spec, f);
    }
    let (w, h) = spec.size();
    let (pw, ph) = (picture.width().min(w) as usize, picture.height().min(h) as usize);
    let grey = spec.look.grey.filter(|_| !matches!(spec.fade, Fade::Under { .. } | Fade::None));
    let tones = spec.look.grey.unwrap_or_else(|| Tones::of(dominant(picture), spec.look.dark));
    let mut out = Pixmap::new(w, h)?;
    let g = tones.ground.to_color_u8();
    let ground = [g.red() as u32, g.green() as u32, g.blue() as u32];
    let k = spec.scale;
    let (down, along, end, text) = match spec.fade {
        Fade::Right { text, .. } => (false, w as usize, pw as f32, Some(text * k)),
        Fade::Down { text, .. } => (true, h as usize, ph as f32, Some(text * k)),
        Fade::Under { text } => (true, h as usize, ph as f32, Some(text * k)),
        Fade::None | Fade::Head(_) | Fade::Stage(_) => (true, h as usize, f32::INFINITY, None),
    };
    // In greys a picture is cut before the text.
    let end = match (grey, text) {
        (Some(_), Some(t)) => end.min((t - 14.0 * k).max(0.0)),
        _ => end,
    };
    let under = matches!(spec.fade, Fade::Under { .. });
    // The share of the ground along the fade, in 256ths, and the opacity.
    let (floor, opacity) = match text {
        Some(t) if t < end => veil(picture, t.max(0.0) as usize, down, &tones, spec.look),
        Some(_) => veil(picture, usize::MAX, down, &tones, spec.look),
        None => (0.0, 1.0),
    };
    let ends_inside = (end as usize) < along;
    let share: Vec<(u32, u32)> = (0..along)
        .map(|i| {
            let x = i as f32 + 0.5;
            let s = match text {
                Some(_) if grey.is_some() => (x >= end) as u8 as f32,
                Some(t) => {
                    // To the plain color at the picture's edge, or a deep shade of it
                    // where the picture fills the card.
                    let all = if under {
                        0.0
                    } else if ends_inside {
                        smooth(end * 0.3, end, x)
                    } else {
                        0.92 * smooth(t * 0.5, end * 1.1, x)
                    };
                    // Longer sideways, where the picture has the whole height to itself,
                    // and short where the picture is all there is.
                    let ramp = if under { 60.0 * k } else if down { (t * 0.55).max(24.0 * k).min(90.0 * k) } else { (t * 0.85).max(24.0 * k).min(160.0 * k) };
                    all.max(floor * smooth(t - ramp, t, x))
                }
                None => 0.0,
            };
            let s = if ends_inside && x >= end { 1.0 } else { s };
            ((s * 256.0).round() as u32, ((1.0 - (1.0 - opacity) * s) * 256.0).round() as u32)
        })
        .collect();
    let src = picture.data();
    let stride = picture.width() as usize * 4;
    for (y, line) in out.data_mut().chunks_exact_mut(w as usize * 4).enumerate() {
        for (x, d) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (s, a) = share[if down { y } else { x }];
            let p = if x < pw && y < ph {
                let i = y * stride + x * 4;
                [src[i], src[i + 1], src[i + 2], src[i + 3]]
            } else {
                [0; 4]
            };
            for c in 0..3 {
                // A see-through picture (a logo) lies on the ground.
                let under = p[c] as u32 + ground[c] * (255 - p[3] as u32) / 255;
                let v = under * (256 - s) + ground[c] * s;
                d[c] = ((v * a) >> 16).min(255) as u8;
            }
            d[3] = ((255 * a) >> 8) as u8;
        }
    }
    if spec.radius > 0.0 {
        round_corners(&mut out, spec.radius * k);
    }
    Some(Backdrop { pixmap: out, tones, tint: None, inks: [tones.accent, tones.muted] })
}

/// A picture made of a color alone, for what has none of its own: a slanting
/// gradient with two soft discs of light.
pub fn tinted(c: Color, w: u32, h: u32) -> Option<Pixmap> {
    let mut pm = Pixmap::new(w.max(1), h.max(1))?;
    let (hue, s, v) = to_hsv(c);
    let (a, b) = (from_hsv(hue - 14.0, s, (v * 1.05).min(1.0), 1.0), from_hsv(hue + 18.0, (s * 1.15).min(1.0), v * 0.5, 1.0));
    let (fw, fh) = (w.max(1) as f32, h.max(1) as f32);
    let side = fw.min(fh);
    let discs = [(fw * 0.12, fh * 0.05, side * 0.62), (fw * 0.72, fh * 0.92, side * 0.5)];
    for (y, line) in pm.data_mut().chunks_exact_mut(w.max(1) as usize * 4).enumerate() {
        for (x, d) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (x as f32, y as f32);
            let mut c = mix(a, b, (x / fw + y / fh) / 2.0);
            for (cx, cy, r) in discs {
                let far = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
                c = mix(c, Color::WHITE, 0.09 * (r + 0.5 - far).clamp(0.0, 1.0));
            }
            let c = c.to_color_u8();
            *d = [c.red(), c.green(), c.blue(), 255];
        }
    }
    Some(pm)
}

/// `pm` scaled to cover `w` x `h` device pixels and cut in the middle.
pub fn cover(pm: &Pixmap, w: u32, h: u32) -> Option<Pixmap> {
    cover_at(pm, w, h, 0.5)
}

/// [`cover`], cut at `at`: 0 keeps the top left (a page), 1 the bottom right.
pub fn cover_at(pm: &Pixmap, w: u32, h: u32, at: f32) -> Option<Pixmap> {
    let mut out = Pixmap::new(w.max(1), h.max(1))?;
    let (w, h) = (out.width(), out.height());
    let (fw, fh) = (w as f32, h as f32);
    let k = (fw / pm.width() as f32).max(fh / pm.height() as f32);
    let (dw, dh) = (pm.width() as f32 * k, pm.height() as f32 * k);
    let mut cv = Canvas::new(out.as_mut(), 0, 0, w, h);
    let small = shrink(pm, (1.0 / k) as usize);
    let pm = small.as_ref().unwrap_or(pm);
    imageview::paint_scaled(&mut cv, pm.as_ref(), ((fw - dw) * at, (fh - dh) * at, dw, dh), (0.0, 0.0, fw, fh), Quality::Best);
    Some(out)
}

/// `pm` made `n` times smaller, every pixel the average of `n` x `n`, so that a large
/// picture shown small is not full of holes. `None`: it need not be.
fn shrink(pm: &Pixmap, n: usize) -> Option<Pixmap> {
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    if n < 2 || w < n || h < n {
        return None;
    }
    let mut out = Pixmap::new((w / n) as u32, (h / n) as u32)?;
    let src = pm.data();
    let all = (n * n) as u32;
    for (y, line) in out.data_mut().chunks_exact_mut(w / n * 4).enumerate() {
        for (x, d) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let mut sum = [all / 2; 4];
            for row in y * n..(y + 1) * n {
                for p in src[(row * w + x * n) * 4..(row * w + (x + 1) * n) * 4].as_chunks::<4>().0 {
                    for (s, v) in sum.iter_mut().zip(p) {
                        *s += *v as u32;
                    }
                }
            }
            *d = sum.map(|s| (s / all) as u8);
        }
    }
    Some(out)
}

/// Gives the picture cut and scaled to `w` x `h` device pixels; runs on the worker.
pub type Load = Box<dyn FnOnce(u32, u32) -> Option<Pixmap> + Send>;

/// Gives the whole picture, uncut and as it is (some 600 px a side are enough); runs on
/// the worker.
pub type Whole = Box<dyn FnOnce() -> Option<Pixmap> + Send>;

#[derive(Clone, Debug, PartialEq)]
struct Key {
    id: String,
    spec: Spec,
}

struct Job {
    slot: u64,
    key: Key,
    load: Load,
}

struct Done(u64, Key, Option<Backdrop>);

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    running: bool,
}

#[derive(Default)]
struct Slot {
    /// Asked for and not here yet.
    wanted: Option<Key>,
    shown: Option<(Key, Rc<Backdrop>)>,
}

/// The backdrops of an app's cards, one per slot.
pub struct Backdrops {
    queue: Arc<Mutex<Queue>>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    wake: UnixStream,
    tell: Arc<Mutex<UnixStream>>,
    slots: HashMap<u64, Slot>,
    failed: HashSet<String>,
}

impl Backdrops {
    pub fn new() -> std::io::Result<Backdrops> {
        let (wake, tell) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        let (tx, rx) = channel();
        Ok(Backdrops { queue: Default::default(), tx, rx, wake, tell: Arc::new(Mutex::new(tell)), slots: HashMap::new(), failed: HashSet::new() })
    }

    /// Readable when one is finished: call [`Backdrops::take`].
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// The backdrop of picture `id` for the card `slot`. The first time `load` goes to
    /// the worker, and until it is done this gives the one the card had (of another
    /// size or picture), if any. `None`: nothing to show yet, or the picture failed.
    pub fn get(&mut self, slot: u64, id: &str, spec: &Spec, load: impl FnOnce() -> Load) -> Option<Rc<Backdrop>> {
        if self.failed.contains(id) {
            self.slots.remove(&slot);
            return None;
        }
        let key = Key { id: id.to_string(), spec: *spec };
        // Made already, for this card or for its twin.
        let made = self.slots.get(&slot).into_iter().chain(self.slots.values()).filter_map(|s| s.shown.as_ref()).find(|(k, _)| *k == key).map(|(_, b)| b.clone());
        let s = self.slots.entry(slot).or_default();
        if let Some(b) = made {
            s.wanted = None;
            s.shown = Some((key, b.clone()));
            return Some(b);
        }
        if s.wanted.as_ref() != Some(&key) {
            s.wanted = Some(key.clone());
            let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.jobs.retain(|j| j.slot != slot);
            q.jobs.push_back(Job { slot, key, load: load() });
            if !q.running {
                q.running = true;
                let (queue, tx, tell) = (self.queue.clone(), self.tx.clone(), self.tell.clone());
                if std::thread::Builder::new().name("backdrops".into()).spawn(move || work(queue, tx, tell)).is_err() {
                    q.running = false;
                }
            }
        }
        s.shown.as_ref().map(|(_, b)| b.clone())
    }

    /// The picture of a page's head ([`crate::head`]), as [`Backdrops::get`] does for a
    /// card.
    pub fn head(&mut self, slot: u64, id: &str, spec: &Spec, load: impl FnOnce() -> Whole) -> Option<Rc<Backdrop>> {
        self.get(slot, id, spec, || {
            let whole = load();
            Box::new(move |_, _| whole())
        })
    }

    /// The tint of the picture in `slot`, for [`crate::app::Cx::set_tint`]: once there is
    /// one, the last one until the next is there.
    pub fn tint(&self, slot: u64) -> Option<crate::tint::Tint> {
        self.slots.get(&slot).and_then(|s| s.shown.as_ref()).and_then(|(_, b)| b.tint)
    }

    /// Paints the ground of the card `slot`: the picture (its id and what loads it), or
    /// a gradient in `plain` when there is none or it failed. Returns the colors to
    /// write on it with and whether the picture is the one shown.
    #[allow(clippy::too_many_arguments)]
    pub fn paint<L: FnOnce() -> Load>(&mut self, cv: &mut Canvas, slot: u64, card: R, radius: f32, fade: Fade, picture: Option<(&str, L)>, plain: Color) -> (Tones, bool) {
        let spec = Spec { w: card.2, h: card.3, scale: cv.scale(), radius, fade, look: Look::current() };
        let picture = picture.filter(|(id, _)| !self.missing(id));
        let has = picture.is_some();
        if let (Some(t), false) = (spec.look.grey, has) {
            self.slots.remove(&slot);
            fill_rrect(cv, card.0, card.1, card.2, card.3, radius, t.ground);
            return (t, false);
        }
        let made = match picture {
            Some((id, load)) => self.get(slot, id, &spec, load),
            None => self.get(slot, &format!("plain {:?}", plain.to_color_u8()), &spec, || Box::new(move |w, h| tinted(plain, w, h)) as Load),
        };
        match made {
            Some(b) => {
                b.paint(cv, card);
                (b.tones, has)
            }
            None => {
                // The very first picture is on its way: a plain card for a moment.
                let t = Tones::of(plain, spec.look.dark);
                fill_rrect(cv, card.0, card.1, card.2, card.3, radius, t.ground);
                (t, true)
            }
        }
    }

    /// Takes the finished ones; whether a card has to be painted again.
    pub fn take(&mut self) -> bool {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        let mut any = false;
        while let Ok(Done(slot, key, made)) = self.rx.try_recv() {
            let Some(s) = self.slots.get_mut(&slot) else { continue };
            if s.wanted.as_ref() != Some(&key) {
                continue;
            }
            s.wanted = None;
            any = true;
            match made {
                Some(b) => s.shown = Some((key, Rc::new(b))),
                None => {
                    self.failed.insert(key.id);
                    s.shown = None;
                }
            }
        }
        any
    }

    /// Whether picture `id` could not be made.
    pub fn missing(&self, id: &str) -> bool {
        self.failed.contains(id)
    }

    /// Forgets the card `slot` (it was removed, or shows no picture now).
    pub fn forget(&mut self, slot: u64) {
        self.slots.remove(&slot);
    }

    /// Tries the failed ones again (the network is back, a file was written).
    pub fn retry(&mut self) {
        self.failed.clear();
    }

    /// Bytes of the backdrops kept.
    pub fn bytes(&self) -> usize {
        self.slots.values().filter_map(|s| s.shown.as_ref()).map(|(_, b)| b.pixmap.data().len()).sum()
    }
}

/// Makes what is queued, then ends: nothing waits while nothing changes.
fn work(queue: Arc<Mutex<Queue>>, tx: Sender<Done>, tell: Arc<Mutex<UnixStream>>) {
    loop {
        let job = {
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            match q.jobs.pop_front() {
                Some(j) => j,
                None => {
                    q.running = false;
                    return;
                }
            }
        };
        let (w, h) = job.key.spec.picture();
        let made = (job.load)(w, h).and_then(|pm| compose(&pm, &job.key.spec));
        let _ = tx.send(Done(job.slot, job.key, made));
        if let Ok(mut s) = tell.lock() {
            let _ = s.write_all(b"1");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DARK: Look = Look { dark: true, veil: 0.9, grey: None };
    const LIGHT: Look = Look { dark: false, veil: 0.9, grey: None };

    fn flat(w: u32, h: u32, c: Color) -> Pixmap {
        let mut pm = Pixmap::new(w, h).unwrap();
        pm.fill(c);
        pm
    }

    fn spec(w: f32, h: f32, scale: f32, fade: Fade, look: Look) -> Spec {
        Spec { w, h, scale, radius: 0.0, fade, look }
    }

    /// The color of a pixel over a desktop of color `behind`.
    fn shown(pm: &Pixmap, x: u32, y: u32, behind: Color) -> Color {
        let p = pm.pixel(x, y).unwrap();
        let k = 1.0 - p.alpha() as f32 / 255.0;
        let l = |v: u8, b: f32| (v as f32 / 255.0 + b * k).min(1.0);
        Color::from_rgba(l(p.red(), behind.red()), l(p.green(), behind.green()), l(p.blue(), behind.blue()), 1.0).unwrap()
    }

    #[test]
    fn a_cover_keeps_the_middle() {
        let mut pm = flat(90, 30, Color::BLACK);
        Canvas::new(pm.as_mut(), 0, 0, 90, 30).fill_rect(resvg::tiny_skia::Rect::from_xywh(30.0, 0.0, 30.0, 30.0).unwrap(), &crate::canvas::paint(Color::WHITE), Default::default(), None);
        let c = cover(&pm, 60, 60).unwrap();
        assert_eq!((c.width(), c.height()), (60, 60));
        assert!([(3, 3), (30, 30), (56, 56)].iter().all(|&(x, y)| c.pixel(x, y).unwrap().red() > 240));
    }

    #[test]
    fn text_can_be_read_over_any_picture() {
        let hues = (0..12).map(|i| from_hsv(i as f32 * 30.0, 1.0, 1.0, 1.0));
        let all: Vec<Color> = [Color::WHITE, Color::BLACK, rgba(128, 128, 128, 1.0), rgba(255, 255, 0, 1.0)].into_iter().chain(hues).collect();
        for look in [DARK, LIGHT, Look { dark: true, veil: 0.84, grey: None }, Look { dark: false, veil: 0.84, grey: None }] {
            for &a in &all {
                // Half of the picture another color: the dominant one is not the worst.
                for &b in &[a, Color::WHITE, Color::BLACK] {
                    for (fade, down) in [(Fade::Right { picture: 60.0, text: 40.0 }, false), (Fade::Down { picture: 60.0, text: 40.0 }, true), (Fade::Down { picture: 40.0, text: 44.0 }, true), (Fade::Under { text: 40.0 }, true)] {
                        let s = spec(100.0, 60.0, 1.0, fade, look);
                        let (w, h) = s.picture();
                        let mut pm = flat(w, h, a);
                        for (i, p) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
                            if i % 2 == 0 {
                                let c = b.to_color_u8();
                                *p = [c.red(), c.green(), c.blue(), 255];
                            }
                        }
                        let made = compose(&pm, &s).unwrap();
                        for behind in [Color::WHITE, Color::BLACK] {
                            for at in 40..60 {
                                for off in 0..2 {
                                    let c = if down { shown(&made.pixmap, 10 + off, at, behind) } else { shown(&made.pixmap, at + off, 10, behind) };
                                    // Rounding of the 8-bit channels takes a little.
                                    assert!(contrast(made.tones.muted, c) >= MIN_CONTRAST - 0.12, "{:?} {a:?} {b:?} {fade:?}", contrast(made.tones.muted, c));
                                    assert!(contrast(made.tones.text, c) >= MIN_CONTRAST, "{a:?}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_picture_shows_where_there_is_no_text() {
        let red = rgba(200, 30, 30, 1.0);
        let made = compose(&flat(60, 40, red), &spec(100.0, 40.0, 1.0, Fade::Right { picture: 60.0, text: 50.0 }, DARK)).unwrap();
        let first = made.pixmap.pixel(0, 5).unwrap();
        assert_eq!((first.red(), first.green(), first.alpha()), (200, 30, 255));
        // Plain at the end, a dark red, and each step darker than the one before.
        assert!(to_hsv(made.tones.ground).0 < 5.0);
        let line: Vec<u8> = (0..60).map(|x| made.pixmap.pixel(x, 5).unwrap().red()).collect();
        assert!(line.windows(2).all(|p| p[1] <= p[0] + 1), "{line:?}");
        assert_eq!(made.pixmap.pixel(70, 5), made.pixmap.pixel(99, 5));
    }

    #[test]
    fn the_dominant_color_is_the_hue_people_see() {
        // A blue picture with a few red pixels, and a grey one.
        let mut pm = flat(64, 64, rgba(30, 60, 180, 1.0));
        for p in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().step_by(9) {
            *p = [250, 10, 10, 255];
        }
        let (h, ..) = to_hsv(dominant(&pm));
        assert!((200.0..250.0).contains(&h), "{h}");
        let (_, s, _) = to_hsv(dominant(&flat(20, 20, rgba(140, 140, 142, 1.0))));
        assert!(s < 0.05);
        assert!(to_hsv(Tones::of(rgba(140, 140, 140, 1.0), true).ground).1 < 0.05);
    }

    #[test]
    fn it_is_made_at_the_device_size() {
        let s = spec(101.0, 60.0, 1.5, Fade::Right { picture: 60.0, text: 40.0 }, LIGHT);
        assert_eq!(s.picture(), (90, 90));
        let made = compose(&tinted(rgba(40, 90, 220, 1.0), 90, 90).unwrap(), &s).unwrap();
        assert_eq!((made.pixmap.width(), made.pixmap.height()), (152, 90));
    }

    fn wait(b: &mut Backdrops) -> bool {
        for _ in 0..200 {
            if b.take() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn the_last_one_stays_until_the_next_is_ready() {
        let mut b = Backdrops::new().unwrap();
        let load = |c: Color| move || -> Load { Box::new(move |w, h| Some(flat(w, h, c))) };
        let small = spec(20.0, 20.0, 1.0, Fade::None, DARK);
        let big = spec(40.0, 20.0, 1.0, Fade::None, DARK);
        assert!(b.get(1, "a", &small, load(Color::WHITE)).is_none());
        assert!(wait(&mut b));
        let first = b.get(1, "a", &small, load(Color::WHITE)).unwrap();
        // Resized: the small one stands in, then the exact one comes.
        assert!(Rc::ptr_eq(&b.get(1, "a", &big, load(Color::WHITE)).unwrap(), &first));
        assert!(wait(&mut b));
        assert_eq!(b.get(1, "a", &big, load(Color::WHITE)).unwrap().pixmap.width(), 40);
        // Another song: the old cover until the new one is here. A twin shares it.
        assert_eq!(b.get(1, "b", &big, load(Color::BLACK)).unwrap().pixmap.pixel(5, 5).unwrap().red(), 255);
        assert!(wait(&mut b));
        let one = b.get(1, "b", &big, load(Color::BLACK)).unwrap();
        assert_eq!(one.pixmap.pixel(5, 5).unwrap().red(), 0);
        assert!(Rc::ptr_eq(&b.get(2, "b", &big, || unreachable!()).unwrap(), &one));
        b.forget(2);
        assert_eq!(b.bytes(), 40 * 20 * 4);
        // One that fails leaves nothing, and is not asked for again.
        assert!(b.get(1, "c", &big, || -> Load { Box::new(|_: u32, _: u32| None::<Pixmap>) }).is_some());
        assert!(wait(&mut b));
        assert!(b.get(1, "c", &big, || unreachable!()).is_none());
        assert!(b.missing("c"));
    }
}
