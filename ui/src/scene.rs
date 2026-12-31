//! Light on a grid of dots: small scenes that stand for a thing (the sun on the sea, the
//! light at the end of a track, seven lit windows), and numbers and words written in the
//! same light. A [`Field`] goes from one to another dot by dot, so a scene becomes its
//! number, or another scene, without anything being swapped.
//!
//! In a scene `x` is 0 in the middle, `y` goes from 0 to 100 downwards, and the answer is
//! how much light there is. Only what is happening now gets a time that moves.

use crate::gpu::{Clip, List, Paper};
use std::cell::RefCell;
use std::f32::consts::PI;
use std::sync::LazyLock;

use crate::tiny_skia::{Color, Pixmap};
use crate::{Canvas, Text, Weight, R};

pub const ROWS: usize = 40;
pub const COLS: usize = 95;
/// Between two dots.
pub const STEP: f32 = 2.5;
/// The grid of a [`Small`] one.
const ACROSS: usize = 46;
const DOWN: usize = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Scene {
    #[default]
    Empty,
    /// The first light on the sea.
    Sun,
    /// The light at the end of the track.
    Train,
    /// A light for each thing, lit when it is done.
    Tasks { done: u8, of: u8 },
    /// The cup from above, the cream that turns and melts.
    Cup,
    /// Light that fills like water, up to this part.
    Battery(f32),
    /// Circles on dark water.
    Rain,
    /// A picture that appears, up to this part; over and over when nobody knows how far.
    Arriving(Option<f32>),
    /// The land from above, and the way.
    Road,
    /// Curtains of light that follow a sound.
    Music,
    /// A door ajar, and something that comes in.
    Door,
    /// A song whose light is being fixed, up to this part.
    Making(f32),
    /// The beam of the projector.
    Film,
    /// Lamps along a way, lit one after the other.
    Steps,
    /// Two lights that answer each other.
    Call,
    /// A world, this part of it in the light.
    Moon(f32),
    /// The day that begins behind the world.
    Dawn,
    /// Seven windows, each lit as high as its day was full; today's breathes.
    Week { full: [f32; 7], today: u8 },
    /// The same world twice, the second one up to this part.
    Copy(Option<f32>),
    /// A sheet, and the light in its folds.
    Page,
    Volume(f32),
    Light(f32),
    Headphones,
    Stick,
    Recording,
    Updates,
    /// A world whose light goes round.
    Think,
    /// A light that looks for something.
    Seek,
}

#[inline]
fn fr(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
fn unit(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

/// From 0 at `a` to 1 at `b`, whichever is the greater.
#[inline]
fn sm(a: f32, b: f32, x: f32) -> f32 {
    let x = unit((x - a) / (b - a));
    x * x * (3.0 - 2.0 * x)
}

#[inline]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn sq(x: f32) -> f32 {
    x * x
}

fn exp(x: f32) -> f32 {
    if x < -9.0 { 0.0 } else { x.exp() }
}

const HASHES: usize = 4096;

fn hashes(a: f64, b: f64, c: f64) -> Vec<f32> {
    (0..HASHES).map(|i| (i as f64 * a + b).sin() * c).map(|x| (x - x.floor()) as f32).collect()
}

static H1: LazyLock<Vec<f32>> = LazyLock::new(|| hashes(12.9898, 1.0, 43758.5453));
static H2: LazyLock<Vec<f32>> = LazyLock::new(|| hashes(78.233, 2.0, 24634.6345));

#[inline]
fn at(h: &[f32], i: i64) -> f32 {
    h[(i & (HASHES as i64 - 1)) as usize]
}

#[inline]
fn spot(x: f32, y: f32, a: f32, b: f32, s: f32) -> f32 {
    exp(-(sq(x - a) + sq(y - b)) / s)
}

/// The light on a ball, below 0 outside of it.
#[inline]
fn ball(dx: f32, dy: f32, lx: f32, ly: f32, lz: f32) -> f32 {
    let r = dx * dx + dy * dy;
    if r > 1.0 { -1.0 } else { unit(dx * lx + dy * ly + (1.0 - r).sqrt() * lz) }
}

fn hills(x: f32, y: f32) -> f32 {
    0.5 + 0.22 * (x * 0.047 + 1.0).sin() * (y * 0.06).cos() + 0.2 * (x * 0.021 - y * 0.04 + 2.0).sin() + 0.1 * (x * 0.09 + y * 0.05).sin()
}

fn road(x: f32) -> f32 {
    57.0 + 17.0 * (x * 0.034 + 0.4).sin() - x * 0.06
}

fn aurora(x: f32, y: f32, t: f32) -> f32 {
    let x = x + 95.0;
    let b = 56.0 + 11.0 * (x * 0.03 + t * 0.5).sin() + 6.0 * (x * 0.071 - t * 0.8).sin();
    let e = ((x * 0.09 + t * 1.3).sin() * (x * 0.043 - t * 0.9).cos()).abs();
    let h = 9.0 + 40.0 * e * (0.55 + 0.45 * (t * 1.9).sin().abs());
    let d = b - y;
    if d > 0.0 { exp(-d / h) * (0.35 + 0.75 * e) * (0.8 + 0.2 * (x * 0.5 + t).sin()) } else { exp(-d * d / 30.0) * (0.5 + 0.5 * e) }
}

impl Scene {
    /// How much light there is at a place, at a time.
    pub fn light(self, x: f32, y: f32, t: f32) -> f32 {
        match self {
            Scene::Empty => 0.0,
            Scene::Sun => {
                let h = 60.0;
                let s = 0.5 + 0.5 * (t * 0.22).sin();
                let sy = 46.0 - 14.0 * s;
                if y < h {
                    let r = x.hypot(y - sy);
                    return if r < 17.0 { 1.05 } else { 0.8 * exp(-(r - 17.0) / 20.0) } + 0.1 * sq(y / h);
                }
                let d = y - h;
                let w = 9.0 + d * 0.75 + 5.0 * (y * 0.8 + t * 1.3).sin();
                0.1 + (0.45 + 0.5 * s) * exp(-sq(x + 3.0 * (y * 0.6 + t).sin()) / (w * w)) * (0.45 + 0.55 * (y * 1.25 - t * 1.6 + (x * 0.12).sin()).sin()) + 0.08 * (y * 1.2 + t).sin()
            }
            Scene::Train => {
                let d = y - 40.0;
                let s = 0.5 + 0.5 * fr(t * 0.11);
                let r2 = x * x + sq(y - 39.0) * 1.3;
                let mut v = exp(-r2 / (22.0 + 200.0 * s)) * 1.2 + 0.34 * exp(-r2 / (1300.0 * s + 300.0));
                if d > 0.0 {
                    let w = d * 0.62 + 0.8;
                    let m = x + d * 0.2;
                    let k = (m.abs() - w).abs();
                    v += 0.95 * exp(-k * k / (1.5 + d * 0.05)) * (0.3 + 0.7 * exp(-d / 50.0));
                    if m.abs() < w * 1.4 {
                        v += 0.34 * sm(0.55, 0.8, fr(34.0 / (d + 5.0) + t * 0.9)) * sm(3.0, 16.0, d);
                    }
                }
                v
            }
            Scene::Tasks { done, of } => {
                let of = of.clamp(1, 9);
                // One alone is nearer.
                let (x, y) = if of == 1 { (x * 0.6 - 6.0, 46.0 + (y - 46.0) * 0.6) } else { (x, y) };
                let gap = (125.0 / f32::from(of)).min(25.0);
                let mut v = 0.0;
                for j in 0..of {
                    let i = f32::from(j);
                    let a = (i - f32::from(of - 1) / 2.0) * gap - 6.0;
                    if (x - a).abs() > 40.0 {
                        continue;
                    }
                    if j < done {
                        let f = 0.92 + 0.08 * (t * 5.0 + i * 2.0).sin() * (t * 3.1 + i).sin();
                        v += f * (1.1 * exp(-sq(x - a) / 9.0 - sq(y - 44.0) / if y < 44.0 { 60.0 } else { 22.0 }) + 0.42 * spot(x, y, a, 45.0, 210.0));
                        if y > 66.0 {
                            v += f * 0.5 * exp(-sq(x - a + 1.5 * (y + t * 2.0).sin()) / (14.0 + (y - 66.0) * 2.0)) * (1.0 - (y - 66.0) / 40.0) * (0.6 + 0.4 * (y * 1.3 - t * 2.0).sin());
                        }
                    } else {
                        // Alone, the ember has to say it all, also when it is small.
                        let (e, g) = if of == 1 { (0.95, 0.4) } else { (0.42, 0.12) };
                        v += e * spot(x, y, a, 50.0, 5.0 + 3.0 * (t * 2.0 + i).sin()) + g * spot(x, y, a, 50.0, 60.0);
                    }
                }
                v
            }
            Scene::Cup => {
                let dy = (y - 50.0) * 1.02;
                let (r, a) = (x.hypot(dy), dy.atan2(x));
                if r > 45.0 {
                    return 0.1 * exp(-(r - 45.0) / 9.0);
                }
                if r > 40.0 {
                    return 0.85 * (0.62 + 0.38 * (a + 2.3).cos());
                }
                if r > 37.0 {
                    return 0.06;
                }
                let w = 0.5 + 0.5 * (a * 2.0 + r * 0.24 - t * 0.75 + 0.6 * (r * 0.12 + t * 0.3).sin()).sin();
                0.1 + 0.82 * w.powf(2.2) * (0.35 + 0.65 * sm(38.0, 18.0, r)) * (0.75 + 0.25 * (a * 3.0 - r * 0.1 + t * 0.4).sin())
            }
            Scene::Battery(part) => {
                let s = (1.0 - part.clamp(0.03, 1.0)) * 100.0 + 2.2 * (x * 0.07 + t * 1.1).sin() + 1.2 * (x * 0.16 - t * 1.7).sin();
                let d = y - s;
                if d < 0.0 {
                    return 0.5 * exp(d / 3.5) + 0.05;
                }
                let c = ((x * 0.11 + (y * 0.09 + t * 0.8).sin() * 1.6 + t * 0.4).sin() + (y * 0.15 - t * 0.6 + x * 0.04).sin()).abs();
                let mut b = 0.0;
                for j in 0..5 {
                    let i = j as f32;
                    let q = fr(t * 0.16 + H1[j]);
                    b += spot(x, y, -70.0 + i * 30.0 + 3.0 * (t + i * 3.0).sin(), 100.0 - q * 62.0, 5.0);
                }
                exp(-d * d / 8.0) * 0.6 + (0.3 + 0.45 * exp(-d / 26.0)) * (1.15 - 0.42 * c) + b * 0.7
            }
            Scene::Rain => {
                let x = x + 119.0;
                let d = sm(14.0, 34.0, y);
                let mut v = 0.1 * d;
                for j in 0..7 {
                    let c = t * 0.3 + j as f32 / 7.0 + H1[j + 3];
                    let l = fr(c);
                    let n = c.floor() as i64 * 13 + j as i64 * 57;
                    let far = at(&H2, n) * 56.0;
                    let k = 0.35 + 0.006 * (36.0 + far);
                    let (dx, dy) = (x - 14.0 - at(&H1, n) * 210.0, (y - 36.0 - far) / k);
                    let g = dx.hypot(dy) - l * 42.0;
                    if g.abs() < 24.0 {
                        v += (1.0 - l) * 1.25 * exp(-g * g / 16.0) * (0.75 + 0.25 * (g * 0.6).cos()) + (1.0 - l) * 0.45 * exp(-sq(g + 11.0) / 12.0) * sm(0.25, 0.4, l);
                    }
                }
                if y < 34.0 {
                    let q = (x / 7.0) as usize & 63;
                    v = v * d + 0.42 * (1.0 - (fr((x + H1[q] * 40.0) / 7.0) - 0.5).abs() * 5.0).max(0.0) * sm(0.55, 1.0, fr(y / 60.0 - t * 1.1 + H2[q]));
                }
                v
            }
            Scene::Arriving(part) => {
                let x = x + 95.0;
                let q = part.map_or_else(|| 0.3 + fr(t * 0.09) * 1.03, |p| p.min(1.0) * 1.12);
                let w = (x + 8.0) / 200.0;
                let e = sm(q, q - 0.16, w);
                let a = 44.0 + 13.0 * (x * 0.052 + 0.8).sin() + 5.0 * (x * 0.13).sin();
                let b = 62.0 + 9.0 * (x * 0.038 + 3.0).sin() + 3.0 * (x * 0.17).sin();
                let c = 80.0 + 4.0 * (x * 0.06 + t * 0.3).sin();
                let v = if y < a {
                    0.14 + 0.3 * sq(y / a) + exp(-(sq(x - 122.0) + sq(y - 22.0)) / 75.0)
                } else if y < b {
                    0.66 - 0.36 * (y - a) / 30.0 + 0.08 * (x * 0.4 + y * 0.3).sin()
                } else if y < c {
                    0.3 - 0.1 * (y - b) / 20.0
                } else {
                    0.2 + 0.35 * exp(-sq(x - 122.0) / 420.0) * (0.5 + 0.5 * (y * 1.7 + t * 2.0).sin())
                };
                let g = if q < 1.1 { exp(-sq(w - q + 0.08) * 1100.0) } else { 0.0 };
                v * e * if q > 1.18 { 1.0 - (q - 1.18) / 0.15 } else { 1.0 } + g * 0.7 + 0.05
            }
            Scene::Road => {
                let x = x + 95.0;
                let h = hills(x, y);
                let l = hills(x + 3.0, y + 3.0) - h;
                let c = (fr(h * 9.0) - 0.5).abs() * 2.0;
                let mut v = 0.08 + (0.1 - l * 2.4).clamp(0.0, 0.22) + 0.14 * sm(0.8, 1.0, c);
                let d = (y - road(x)).abs();
                let px = 30.0 + fr(t * 0.09) * 112.0;
                if x > 26.0 && x < 146.0 {
                    v = v * sm(2.0, 9.0, d) + exp(-d * d / 5.0) * if x < px { 1.0 } else { 0.6 };
                }
                v + spot(x, y, px, road(px), 26.0) + spot(x, y, 146.0, road(146.0), 70.0) * (0.8 + 0.25 * (t * 2.4).sin())
            }
            Scene::Music => aurora(x, y, t),
            Scene::Door => {
                let x = x - 2.0;
                let o = 0.5 + 0.5 * (t * 0.5).sin();
                let (w, f) = (5.0 + 4.5 * o, 60.0);
                if y < f {
                    let mut v = if y > 8.0 && x > -w && x < w { 1.1 } else { 0.0 };
                    v += 0.38 * exp(-(x.abs() - w).max(0.0) / (7.0 + 6.0 * o)) * sm(2.0, 14.0, y);
                    return if x > w && x < w + 3.0 && y > 8.0 { v * 0.35 } else { v };
                }
                let d = y - f;
                let (c, h) = (-d * 0.45, w + d * (0.62 + 0.4 * o));
                let k = (x - c).abs() - h;
                let v = if k < 0.0 { 0.95 - 0.012 * d } else { exp(-k / 3.0) * 0.6 } * (0.92 + 0.08 * (d * 0.7).sin());
                let q = sm(0.0, 0.5, fr(t * 0.12));
                let py = mix(f - 3.0, f + 17.0, q);
                let (s, a) = (0.5 + 0.6 * q, x + (py - f) * 0.45);
                if (a + (y - py) * 0.4).abs() < 11.0 * s && (y - py).abs() < 4.6 * s { 0.12 } else { v }
            }
            Scene::Making(part) => {
                let f = -100.0 + unit(part) * 200.0;
                let v = aurora(x, y, 4.0 + x * 0.004);
                if x < f { v * 1.1 } else { v * 0.2 + 0.9 * exp(-sq(x - f) / 14.0) * exp(-sq(y - 48.0) / 700.0) }
            }
            Scene::Film => {
                let d = 78.0 - x;
                let a = (y - 26.0 - d * 0.13) / (d * 0.24 + 2.0);
                let k = 0.82 + 0.18 * (t * 17.0).sin() * (t * 7.3).sin();
                let mut v = 0.0;
                if d > 0.0 {
                    v = exp(-a.powi(4)) * (0.42 + 0.7 * exp(-d / 60.0)) * k * (0.8 + 0.2 * (a * 7.0 + t * 0.8 + x * 0.03).sin());
                    let n = (x * 0.4) as i64 * 53 + (y * 0.4) as i64 * 97 + (t * 2.2) as i64 * 31;
                    if a.abs() < 1.0 && at(&H1, n) > 0.965 {
                        v += 0.6;
                    }
                }
                v + 1.2 * spot(x, y, 78.0, 26.0, 34.0) * k + 0.05
            }
            Scene::Steps => {
                let mut v = 0.05 + 0.1 * exp(-sq(y - 40.0) / 30.0);
                for j in (0..7).rev() {
                    let z = 1.0 + j as f32 * 0.55;
                    let (a, g, l) = (46.0 - 88.0 / z, 42.0 + 46.0 / z, 42.0 - 14.0 / z);
                    let on = 0.42 + 0.58 * sm(0.0, 1.0, 1.4 - (((t * 1.1) % 9.0) - 1.0 - (6 - j) as f32).abs() * 0.55);
                    v += on * (1.3 * spot(x, y, a, l, 90.0 / (z * z) + 4.0) + 0.5 * spot(x, y, a, l, 800.0 / (z * z)));
                    v += on * 0.8 * exp(-sq(x - a - 6.0 / z) / (800.0 / (z * z)) - sq(y - g) / (46.0 / (z * z)));
                    if (x - a).abs() < 1.1 / z + 0.6 && y > l && y < g {
                        v += 0.16;
                    }
                }
                v
            }
            Scene::Call => {
                let who = (t * 0.8).sin();
                let v1 = unit(who * 3.0 + 0.4) * (0.4 + 0.6 * ((t * 7.3).sin() * (t * 3.1).sin()).abs());
                let v2 = unit(-who * 3.0 + 0.4) * (0.4 + 0.6 * ((t * 6.1 + 1.0).sin() * (t * 2.7).sin()).abs());
                let one = |r: f32, k: f32| if r < 7.0 + 4.0 * k { 1.05 } else { 0.75 * exp(-(r - 7.0 - 4.0 * k) / (5.0 + 15.0 * k)) } + k * 0.34 * exp(-r / 42.0) * (0.5 + 0.5 * (r * 0.42 - t * 7.0).cos());
                one((x + 46.0).hypot(y - 50.0), v1) + one((x - 34.0).hypot(y - 50.0), v2)
            }
            Scene::Moon(part) => {
                let (dx, dy) = ((x - 6.0) / 41.0, (y - 50.0) / 41.0);
                // The light comes more from the side the less of it is seen.
                let a = (2.0 * unit(part) - 1.0).acos() * 0.66;
                let l = ball(dx, dy, 0.91 * a.sin(), -0.25, 0.91 * a.cos());
                if l < 0.0 {
                    let d = (dx.hypot(dy) - 1.0) * 41.0;
                    let s = at(&H1, (x / STEP + 200.0) as i64 * 37 + (y / STEP) as i64 * 91);
                    return 0.3 * exp(-d / 9.0) + if s > 0.988 { 0.35 + 0.5 * (t + s * 900.0).sin().abs() } else { 0.0 };
                }
                let z = (1.0 - dx * dx - dy * dy).max(0.0).sqrt();
                let u = dx + t * 0.02;
                let m = (u * 4.1 + dy * 2.3).sin() * (dy * 4.7 - u * 1.7).cos() + 0.6 * (u * 8.3 - dy * 5.1).sin();
                0.06 + l * 1.1 * (1.0 - 0.26 * sm(0.3, 1.2, m) * z)
            }
            Scene::Dawn => {
                let s = 0.5 + 0.5 * (t * 0.35).sin();
                let d = x.hypot(y - 212.0) - 156.0;
                if d < 0.0 {
                    return 0.5 * exp(d / 1.8) * exp(-x * x / 2600.0) + 0.03;
                }
                exp(-d / (3.0 + 3.0 * s)) * exp(-x * x / (1800.0 + 2400.0 * s)) + 0.5 * exp(-d / (12.0 + 14.0 * s)) * exp(-x * x / (1500.0 + 2200.0 * s)) + 1.1 * exp(-(x * x + d * d * 1.4) / (40.0 + 110.0 * s))
            }
            Scene::Week { full, today } => {
                for (j, part) in full.into_iter().enumerate() {
                    let a = x - (j as f32 - 3.0) * 19.0;
                    let n = unit(part) * 72.0;
                    if a.abs() <= 6.6 && y > 14.0 && y < 86.0 {
                        let top = 86.0 - n;
                        if n > 0.0 && y > top {
                            let own = if j == usize::from(today) { 0.9 + 0.1 * (t * 2.0).sin() } else { 0.74 };
                            return own * (0.35 + 0.65 * (86.0 - y) / (86.0 - top)) + 0.25 * exp(-(y - top) / 4.0);
                        }
                        return 0.13;
                    }
                    if a.abs() < 9.5 && y <= 86.0 {
                        return if n > 0.0 && y > 86.0 - n { 0.2 * exp(-(a.abs() - 6.6) / 2.0) + 0.03 } else { 0.03 };
                    }
                }
                0.03
            }
            Scene::Copy(part) => {
                let q = part.map_or_else(|| fr(t * 0.09), unit);
                let l = |a: f32| ball((x - a) / 23.0, (y - 52.0) / 23.0, -0.45, -0.45, 0.78);
                let (a, b) = (l(-40.0), l(28.0));
                let mut v = 0.0;
                if a >= 0.0 {
                    v = 0.08 + a;
                }
                if b >= 0.0 {
                    let e = (x - 3.0) / 50.0;
                    v = if e < q { 0.08 + b } else { 0.1 + 0.75 * exp(-sq(e - q) * 500.0) };
                }
                if x > -15.0 && x < 3.0 && q < 1.0 {
                    v += 0.65 * exp(-sq(y - 52.0) / 7.0) * (0.5 + 0.5 * (x * 0.7 - t * 6.0).sin());
                }
                v + if a < 0.0 { 0.16 * exp(-((x + 40.0).hypot(y - 52.0) - 23.0) / 7.0) } else { 0.0 } + if b < 0.0 { 0.12 * exp(-((x - 28.0).hypot(y - 52.0) - 23.0) / 7.0) } else { 0.0 }
            }
            Scene::Page => {
                let a = -0.13 + 0.03 * (t * 0.4).sin();
                let dy = y - 50.0;
                let (u, v) = ((x * a.cos() - dy * a.sin()) / 47.0, (x * a.sin() + dy * a.cos()) / 41.0);
                let o = 0.5 + 0.5 * (t * 0.55).sin();
                if u.abs() > 1.0 || v.abs() > 1.0 {
                    return 0.2 * exp(-((u.abs() - 1.0).max(0.0) * 47.0).hypot((v.abs() - 1.0).max(0.0) * 41.0) / 6.0);
                }
                let k = (v + 1.0) * 1.5;
                let b = k.floor().min(2.0);
                let f = k - b;
                let l = if b < 1.0 { mix(0.22, 1.0, f.powf(0.6 + o)) } else if b < 2.0 { mix(0.42, 0.8, f) } else { mix(0.12 + 0.15 * o, 0.6, f) };
                l * (0.82 + 0.18 * u)
            }
            Scene::Volume(level) => {
                let (r, a) = ((x + 46.0).hypot(y - 50.0), (y - 50.0).atan2(x + 46.0));
                1.2 * exp(-r * r / 150.0) + if level > 0.01 { 1.25 * exp(-r / (8.0 + 130.0 * level)) * sm(1.15, 0.75, a.abs()) * (0.5 + 0.5 * (r * 0.42 - t * 5.0).cos()) } else { 0.0 }
            }
            Scene::Light(level) => {
                let (r, c) = (x.hypot(y - 50.0), 7.0 + 13.0 * level);
                if r < c { 1.05 } else { 0.85 * exp(-(r - c) / (4.0 + 22.0 * level)) }
            }
            Scene::Headphones => {
                let k = 0.75 + 0.25 * (t * 4.0).sin().abs();
                let e = (x / 36.0).hypot((y - 60.0) / 44.0);
                let side = sq(x.abs() - 36.0);
                1.1 * exp(-side / 50.0 - sq(y - 62.0) / 150.0) * k + 0.45 * exp(-side / 260.0 - sq(y - 62.0) / 420.0) + if y < 62.0 { 0.8 * exp(-sq(e - 1.0) * 260.0) } else { 0.0 }
            }
            Scene::Stick => {
                let q = sm(0.0, 0.9, t);
                let e = mix(66.0, 4.0, q);
                let dy = sq(y - 50.0);
                let mut v = if x > e && x < e + 62.0 && (y - 50.0).abs() < 11.0 { 0.95 - 0.006 * (x - e) } else { 0.0 };
                v += q * 0.9 * exp(-sq(x - 2.0) / 12.0) * exp(-dy / 900.0);
                v + if x < 2.0 { sm(0.7, 1.4, t) * 0.75 * exp((x - 2.0) / 26.0) * exp(-dy / (500.0 + x * x)) } else { 0.0 }
            }
            Scene::Recording => {
                let r = x.hypot(y - 50.0);
                if r < 13.0 + 1.5 * (t * 4.0).sin() { 1.1 } else { 0.95 * exp(-sq(r - 31.0) / 9.0) + 0.42 * exp(-(r - 31.0).abs() / 7.0) }
            }
            Scene::Updates => {
                let r = x.hypot(y - 50.0);
                let a = fr((y - 50.0).atan2(x) / (2.0 * PI) - t * 0.55);
                exp(-sq(r - 30.0) / 42.0) * (0.12 + a.powf(2.2)) + 0.25 * exp(-r / 16.0)
            }
            Scene::Think => {
                let (dx, dy) = (x / 36.0, (y - 50.0) / 36.0);
                let l = ball(dx, dy, 0.9 * (t * 2.3).cos(), 0.35 * (t * 1.4).sin(), 0.42 + 0.4 * (t * 2.3).sin());
                let r = dx.hypot(dy);
                if l < 0.0 { 0.34 * exp(-(r - 1.0) * 36.0 / 8.0) } else { 0.09 + 0.95 * l + 0.5 * exp(-sq(r - 0.97) * 300.0) }
            }
            Scene::Seek => {
                let (a, b) = (52.0 * (t * 1.5).sin(), 50.0 + 16.0 * (t * 2.3 + 1.0).sin());
                let r = (x - a).hypot(y - b);
                let line = (y / STEP) as i64;
                let n = at(&H1, (x / STEP + 100.0) as i64 * 3 + line / 2 * 61);
                let w = if line % 4 < 2 && n > 0.3 && x.abs() < 80.0 && y > 12.0 && y < 90.0 { 1.0 } else { 0.0 };
                if r < 17.0 { 0.55 + 0.45 * w } else { 0.4 * exp(-(r - 17.0) / 5.0) + 0.1 * w }
            }
        }
    }
}

/// A number or a short word as light on the grid.
#[derive(Clone, Debug)]
pub struct Written {
    g: Vec<f32>,
    /// The light around it, for the hour.
    halo: Vec<f32>,
    /// How wide it is, in the units of a scene.
    pub wide: f32,
}

impl Written {
    /// `hour`: large, with its light around it.
    pub fn new(text: &mut Text, s: &str, hour: bool) -> Written {
        // Three pixels for each dot.
        const F: usize = 3;
        let (w, h) = (COLS * F, ROWS * F);
        let mut size = if hour { 84.0 } else { 49.0 };
        let room = w as f32 - 12.0;
        let mut wide = text.width(s, size, Weight::Medium);
        if wide > room {
            size *= room / wide;
            wide = room;
        }
        let none = Written { g: vec![0.0; COLS * ROWS], halo: Vec::new(), wide: 0.0 };
        let Some(mut pm) = Pixmap::new(w as u32, h as u32) else { return none };
        pm.fill(Color::BLACK);
        text.draw_center(&mut Canvas::new(pm.as_mut(), 0, 0, w as u32, h as u32), s, w as f32 / 2.0, 77.0, size, Weight::Medium, Color::WHITE);
        let ink: Vec<f32> = pm.data().chunks_exact(4).map(|p| f32::from(p[0]) / 255.0).collect();
        let down = |ink: &[f32]| {
            let mut g = vec![0.0; COLS * ROWS];
            for (i, v) in ink.iter().enumerate() {
                g[i / w / F * COLS + i % w / F] += v / (F * F) as f32;
            }
            g
        };
        let halo = if hour {
            let mut soft = ink.clone();
            // Three boxes are as good as a bell.
            for _ in 0..3 {
                soft = blurred(&soft, w, h, 12);
            }
            down(&ink.iter().zip(&soft).map(|(i, s)| i + s * (1.0 - i)).collect::<Vec<_>>())
        } else {
            Vec::new()
        };
        Written { g: down(&ink), halo, wide: wide / F as f32 * STEP }
    }

    fn at(&self, c: i32, r: i32) -> f32 {
        if c < 0 || r < 0 || c >= COLS as i32 || r >= ROWS as i32 { 0.0 } else { self.g[r as usize * COLS + c as usize] }
    }
}

fn blurred(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let line = |out: &mut Vec<f32>, n: usize, get: &dyn Fn(usize) -> f32| {
        let mut sum: f32 = (0..r.min(n)).map(get).sum();
        for i in 0..n {
            if i + r < n {
                sum += get(i + r);
            }
            if i > r {
                sum -= get(i - r - 1);
            }
            out.push(sum / (2 * r + 1) as f32);
        }
    };
    let mut a = Vec::with_capacity(v.len());
    for y in 0..h {
        line(&mut a, w, &|x| v[y * w + x]);
    }
    let mut b = Vec::with_capacity(v.len());
    for x in 0..w {
        line(&mut b, h, &|y| a[y * w + x]);
    }
    (0..v.len()).map(|i| b[i % w * h + i / w]).collect()
}

/// What a field shows.
#[derive(Clone, Copy, Debug)]
pub enum Sight<'a> {
    Scene(Scene),
    Words(&'a Written),
    /// The hour, and how much of the water under it is seen.
    Hour(&'a Written, f32),
}

impl Sight<'_> {
    fn at(&self, c: usize, r: usize, t: f32) -> f32 {
        let y = (r as f32 + 0.5) * STEP;
        match self {
            Sight::Scene(s) => s.light((c as f32 - (COLS - 1) as f32 / 2.0) * STEP, y, t),
            Sight::Words(w) => w.g[r * COLS + c] * 1.6 - 0.12,
            Sight::Hour(w, water) => {
                if y < 65.0 {
                    return w.g[r * COLS + c].max(water * 0.3 * w.halo.get(r * COLS + c).copied().unwrap_or(0.0));
                }
                if *water <= 0.0 {
                    return 0.0;
                }
                // It stands on the water, and the water moves.
                let row = ((64.0 - (y - 66.0) * 1.45) / STEP).floor() as i32;
                let col = c as i32 + (0.9 * (y * 0.75 + t * 2.2).sin() + 0.5 * (y * 1.7 - t * 1.4).sin()).round() as i32;
                water * 0.62 * w.at(col, row) * (1.0 - (y - 66.0) / 40.0) * (0.75 + 0.25 * (y * 1.1 - t * 2.0).sin())
            }
        }
    }
}

/// How much of the way to go is done in `dt` seconds, `rate` being that of a frame at 60.
fn pace(rate: f32, dt: f32) -> f32 {
    1.0 - (1.0 - rate.clamp(0.0, 0.999)).powf(dt * 60.0)
}

/// [`pace`] for dots that are each a little quicker or slower than the next.
fn paces(rate: impl Fn(f32) -> f32, dt: f32) -> [f32; 32] {
    std::array::from_fn(|i| pace(rate((i as f32 + 0.5) / 32.0), dt))
}

/// How large a dot is for its light: x to the power of 0.8, which there are thousands of.
static SWELL: LazyLock<Vec<f32>> = LazyLock::new(|| (0..=256).map(|i| (i as f32 / 256.0).powf(0.8)).collect());

#[inline]
fn swell(v: f32) -> f32 {
    SWELL[(v * 256.0 + 0.5) as usize & 511]
}

/// The dots of one thing: each goes towards the light there is where it stands.
#[derive(Clone, Debug)]
pub struct Field {
    g: Vec<f32>,
    /// The light there was when its row was last looked at.
    to: Vec<f32>,
    turns: usize,
    /// How many times in a row nothing changed.
    calm: usize,
    /// The first row that changed the last time, ROWS if none.
    pub from: usize,
    /// The time of its scene, which moves only for what is happening.
    pub t: f32,
    /// It counts the changes of `g`.
    rev: u64,
    /// The dots of the last picture, for where and which change they were.
    kept: RefCell<Kept>,
}

type Kept = (Option<(u64, Spot, f32)>, List);

impl Default for Field {
    fn default() -> Field {
        Field { g: vec![0.0; COLS * ROWS], to: vec![0.0; COLS * ROWS], turns: 0, calm: 0, from: 0, t: 0.0, rev: 0, kept: RefCell::default() }
    }
}

/// Where a field is painted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    /// The middle of the scene and its top.
    pub x: f32,
    pub y: f32,
    /// Pixels for one of the scene's units.
    pub k: f32,
    pub color: Color,
    pub alpha: f32,
    /// A dot that is fully lit, in parts of the distance to the next one.
    pub swell: f32,
    /// The edges melt into the dark.
    pub melt: bool,
    /// The card it is on, with the room its words need; how far it is inside of it (1) and
    /// not on the whole screen (0).
    pub card: Option<Card>,
    /// It falls apart, 0 to 1.
    pub fall: f32,
    /// It has no shape yet, 0 to 1: its dots are strewn about.
    pub mist: f32,
}

/// How far mist takes a dot, in the scene's units.
const MIST: f32 = 34.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Card {
    pub area: R,
    pub radius: f32,
    /// Pixels for one of the drawing's units.
    pub k: f32,
    /// Words on the left half too.
    pub wide: bool,
    pub inside: f32,
    pub screen: R,
}

impl Field {
    /// As dark as it was before anything.
    pub fn clear(&mut self) {
        self.g.fill(0.0);
        self.rev += 1;
    }

    /// The dots of another field: what this one shows from now on begins there.
    pub fn take(&mut self, from: &Field) {
        self.g.copy_from_slice(&from.g);
        self.rev += 1;
    }

    pub fn dark(&self) -> bool {
        self.g.iter().all(|v| *v < 0.03)
    }

    /// Goes on by `dt` seconds towards `sight`. `fast`: how many times as quick. `lit`: how
    /// much each column has of its light already. Gives how much the most changed dot did.
    pub fn turn(&mut self, sight: &Sight, dt: f32, fast: f32, still: bool, lit: impl Fn(usize) -> f32) -> f32 {
        // Each row looks at its light some fifteen times a second, and goes there at every turn.
        let every = if still { 1 } else { (0.066 / dt.max(0.001)) as usize }.clamp(1, 4);
        self.turns += 1;
        let paces = paces(|h| (0.12 + 0.14 * h) * fast * 1.3, dt);
        let mut most = 0.0f32;
        self.from = ROWS;
        for c in 0..COLS {
            let on = lit(c);
            for r in 0..ROWS {
                let i = r * COLS + c;
                if on <= 0.0 {
                    self.to[i] = 0.0;
                } else if (r + self.turns) % every == 0 {
                    self.to[i] = unit(sight.at(c, r, self.t));
                }
                let to = self.to[i] * on;
                let v = &mut self.g[i];
                let was = *v;
                *v = if still { to } else { *v + (to - *v) * paces[(H1[i] * 32.0) as usize & 31] };
                if *v < 0.012 {
                    *v = 0.0;
                }
                if *v != was {
                    self.from = self.from.min(r);
                    most = most.max((*v - was).abs());
                }
            }
        }
        self.rev += u64::from(most > 0.0);
        // It is at rest when every row has looked.
        self.calm = if most < 0.002 { self.calm + 1 } else { 0 };
        if self.calm < every { most.max(0.002) } else { most }
    }

    pub fn paint(&self, on: &mut impl Paper, s: &Spot) {
        let step = STEP * s.k;
        let reach = step + (s.fall * 700.0 + s.mist * MIST) * s.k;
        if s.alpha <= 0.004 || !on.sees(s.x - 50.0 * step - reach, s.y - step, 100.0 * step + 2.0 * reach, 42.0 * step + reach) {
            return;
        }
        let clip = s.card.map(|c| {
            let e = |a: f32, b: f32| mix(a, b, c.inside);
            let (x0, y0) = (e(c.screen.0, c.area.0), e(c.screen.1, c.area.1));
            let (x1, y1) = (e(c.screen.0 + c.screen.2, c.area.0 + c.area.2), e(c.screen.1 + c.screen.3, c.area.1 + c.area.3));
            (x0, y0, x1 - x0, y1 - y0, c.radius)
        });
        if let Some(list) = on.list() {
            // Most of the things on the screen stand still: their dots are those of before.
            let mut kept = self.kept.borrow_mut();
            if kept.0 != Some((self.rev, *s, list.scale())) {
                let mut own = List::new(list.scale());
                self.lay(&mut own, s, clip);
                *kept = (Some((self.rev, *s, list.scale())), own);
            }
            return list.add(&kept.1);
        }
        self.lay(on, s, clip);
    }

    fn lay(&self, on: &mut impl Paper, s: &Spot, clip: Option<Clip>) {
        let step = STEP * s.k;
        let z = s.card.map_or(0.0, |c| c.inside);
        let card = s.card.filter(|_| z > 0.0);
        // What is the same all along a column: its place, how far it melts, and what the name
        // (above), the value (below) and the words beside them leave of it.
        let cols: [(f32, f32, [f32; 3]); COLS] = std::array::from_fn(|c| {
            let x = (c as f32 - (COLS - 1) as f32 / 2.0) * STEP;
            let px = s.x + x * s.k;
            let melt = if s.melt { sm(118.0, 92.0, x.abs()) } else { 1.0 };
            let Some(q) = card else { return (px, melt, [0.0; 3]) };
            let (l, _, w, _) = q.area;
            if z > 0.98 && (px < l - 3.0 * q.k || px > l + w + 3.0 * q.k) {
                return (px, 0.0, [0.0; 3]);
            }
            let dx = (px - l) / q.k;
            (px, melt, [1.0 - sm(120.0, 165.0, dx), 1.0 - sm(140.0, 195.0, dx), if q.wide { 1.0 - sm(170.0, 250.0, dx) } else { 0.0 }])
        });
        let mut pen = on.pen(s.color, clip);
        for r in 0..ROWS {
            let y = (r as f32 + 0.5) * STEP;
            let py = s.y + y * s.k;
            if s.fall == 0.0 && !pen.row(py, step + s.mist * MIST * s.k) {
                continue;
            }
            let ends = if s.melt { mix(sm(-2.0, 9.0, y) * sm(102.0, 86.0, y), 1.0, z) } else { 1.0 };
            let (head, foot) = card.map_or((0.0, 0.0), |q| {
                let (dy, h) = ((py - q.area.1) / q.k, q.area.3 / q.k);
                (1.0 - sm(36.0, 52.0, dy), sm(h - 46.0, h - 34.0, dy))
            });
            for (c, (px, melt, [over, under, side])) in cols.iter().enumerate() {
                let i = r * COLS + c;
                let v = self.g[i];
                if v < 0.03 {
                    continue;
                }
                let mut a = (0.2 + 0.8 * v) * melt * ends;
                if card.is_some() {
                    a *= 1.0 - z * 0.96 * (head * over).max(foot * under).max(*side);
                }
                if a < 0.04 {
                    continue;
                }
                let radius = step * (0.05 + s.swell * swell(v));
                let (mut px, mut py) = (*px, py);
                if s.mist > 0.0 {
                    // Most stay close, a few go far.
                    let (n, far) = (H1[i] * 97.0, (H1[i] * 57.0).fract());
                    let away = s.mist * MIST * (0.15 + 0.85 * far * far) * s.k;
                    (px, py) = (px + n.cos() * away, py + n.sin() * away);
                }
                if s.fall > 0.0 {
                    let n = H1[i];
                    px += (n * 40.0).sin() * s.fall * 70.0 * s.k / 4.3;
                    py += s.fall * s.fall * (130.0 + n * 420.0) * s.k / 4.3;
                }
                pen.dot(px, py, radius, a * s.alpha);
            }
        }
    }
}

/// A scene where there is little room: only its brightest part is kept.
#[derive(Clone, Debug)]
pub struct Small {
    g: Vec<f32>,
    /// The light there was when its row was last looked at.
    to: Vec<f32>,
    turns: usize,
}

impl Default for Small {
    fn default() -> Small {
        Small { g: vec![0.0; ACROSS * DOWN], to: vec![0.0; ACROSS * DOWN], turns: 0 }
    }
}

impl Small {
    pub fn clear(&mut self) {
        self.g.fill(0.0);
        self.to.fill(0.0);
        self.turns = 0;
    }

    /// Goes on towards `sight`; gives how far from the middle it reaches, in dots.
    pub fn turn(&mut self, sight: &Sight, t: f32, dt: f32, still: bool) -> f32 {
        let mut far = 6.0f32;
        let near = pace(0.26, dt);
        // As in a [`Field`]: a row looks at its light every other turn or so, and goes there at each.
        let every = if still || self.turns == 0 { 1 } else { (0.05 / dt.max(0.001)) as usize }.clamp(1, 3);
        self.turns += 1;
        for r in 0..DOWN {
            let looks = (r + self.turns) % every == 0;
            for c in 0..ACROSS {
                let i = r * ACROSS + c;
                if looks {
                    let from = c as f32 - (ACROSS - 1) as f32 / 2.0;
                    self.to[i] = match sight {
                        Sight::Scene(s) => {
                            let (x, y) = (from * 4.6, 8.0 + (r as f32 + 0.5) * 4.2);
                            // (Nothing is lit where it would not be seen.)
                            let edge = sm(1.0, 0.62, (x / 92.0).hypot((y - 50.0) / 62.0));
                            if edge > 0.0 { unit((s.light(x, y, t) - 0.14) * 1.5) * edge } else { 0.0 }
                        }
                        Sight::Words(w) | Sight::Hour(w, _) => unit(w.at((from * 1.36 + (COLS - 1) as f32 / 2.0).round() as i32, ((r as f32 + 0.5) * 1.36 + 6.0).round() as i32) * 1.5),
                    };
                }
                let v = &mut self.g[i];
                *v = if still { self.to[i] } else { *v + (self.to[i] - *v) * near };
                if *v > 0.3 {
                    far = far.max((c as f32 - ACROSS as f32 / 2.0).abs());
                }
            }
        }
        far
    }

    /// Paints it around a middle, its dots `step` pixels from each other.
    pub fn paint(&self, on: &mut impl Paper, (x, y): (f32, f32), step: f32, color: Color, alpha: f32) {
        let mut pen = on.pen(color, None);
        for r in 0..DOWN {
            for c in 0..ACROSS {
                let v = self.g[r * ACROSS + c];
                if v >= 0.05 {
                    let (px, py) = (x + (c as f32 - (ACROSS - 1) as f32 / 2.0) * step, y + (r as f32 - DOWN as f32 / 2.0) * step);
                    pen.dot(px, py, step * (0.07 + 0.42 * swell(v)), (((v * 6.0).floor().min(5.0) + 1.2) / 7.0 * alpha).min(1.0));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Scene; 28] = [
        Scene::Sun,
        Scene::Train,
        Scene::Tasks { done: 3, of: 5 },
        Scene::Cup,
        Scene::Battery(0.64),
        Scene::Rain,
        Scene::Arriving(None),
        Scene::Arriving(Some(1.0)),
        Scene::Road,
        Scene::Music,
        Scene::Door,
        Scene::Making(0.5),
        Scene::Film,
        Scene::Steps,
        Scene::Call,
        Scene::Moon(0.8),
        Scene::Dawn,
        Scene::Week { full: [0.5, 0.7, 0.9, 0.0, 0.0, 0.0, 0.0], today: 2 },
        Scene::Copy(Some(0.4)),
        Scene::Page,
        Scene::Volume(0.5),
        Scene::Light(0.5),
        Scene::Headphones,
        Scene::Stick,
        Scene::Recording,
        Scene::Updates,
        Scene::Think,
        Scene::Seek,
    ];

    fn settled(s: &Sight) -> Field {
        let mut f = Field { t: 3.0, ..Default::default() };
        f.turn(s, 0.0, 1.0, true, |_| 1.0);
        f
    }

    #[test]
    fn every_scene_has_light_and_shade_at_any_time() {
        for s in ALL {
            for t in [0.0, 1.7, 9.3, 400.0, 90_000.0] {
                let v: Vec<f32> = (0..ROWS * COLS).map(|i| Sight::Scene(s).at(i % COLS, i / COLS, t)).collect();
                assert!(v.iter().all(|v| v.is_finite()), "{s:?} at {t}");
                // (A stick that is not in yet is the only one that comes in from outside.)
                assert!(v.iter().any(|v| *v > 0.5) && v.iter().any(|v| *v < 0.3), "{s:?} at {t}");
            }
        }
    }

    #[test]
    fn a_level_is_seen() {
        let sum = |s: Scene| settled(&Sight::Scene(s)).g.iter().sum::<f32>();
        assert!(sum(Scene::Battery(0.9)) > sum(Scene::Battery(0.2)) * 2.0);
        assert!(sum(Scene::Volume(1.0)) > sum(Scene::Volume(0.0)) * 3.0);
        assert!(sum(Scene::Tasks { done: 5, of: 5 }) > sum(Scene::Tasks { done: 0, of: 5 }) * 3.0);
        assert!(sum(Scene::Moon(1.0)) > sum(Scene::Moon(0.1)) * 1.5);
    }

    #[test]
    fn a_scene_becomes_a_number_dot_by_dot() {
        let mut text = Text::new();
        let w = Written::new(&mut text, "16:20", true);
        assert!(w.wide > 60.0 && w.wide < 240.0);
        let end = settled(&Sight::Hour(&w, 1.0));
        let mut f = settled(&Sight::Scene(Scene::Sun));
        let far = |f: &Field| f.g.iter().zip(&end.g).map(|(a, b)| (a - b).abs()).sum::<f32>();
        let mut was = far(&f);
        f.t = 3.0;
        for _ in 0..5 {
            for _ in 0..6 {
                f.turn(&Sight::Hour(&w, 1.0), 1.0 / 60.0, 1.0, false, |_| 1.0);
            }
            let now = far(&f);
            assert!(now < was * 0.6 || now < 1.0, "{now} of {was}");
            was = now;
        }
        // Nothing under the hour where there is no water.
        let dry = settled(&Sight::Hour(&w, 0.0));
        assert!(dry.g[27 * COLS..].iter().all(|v| *v == 0.0) && !dry.dark());
        assert!(Written::new(&mut text, "a long word that never fits", false).wide < COLS as f32 * STEP);
    }

    #[test]
    fn the_dots_stay_in_their_card_and_off_its_words() {
        let mut pm = Pixmap::new(300, 200).unwrap();
        let f = Field { g: vec![1.0; COLS * ROWS], ..Default::default() };
        let card = Card { area: (20.0, 10.0, 251.0, 177.0), radius: 28.0, k: 1.0, wide: false, inside: 1.0, screen: (0.0, 0.0, 300.0, 200.0) };
        f.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 300, 200), &Spot { x: 163.0, y: 10.0, k: 1.77, color: Color::WHITE, alpha: 1.0, swell: 0.44, melt: true, card: Some(card), fall: 0.0, mist: 0.0 });
        let lit = |x0: u32, y0: u32, x1: u32, y1: u32| (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|(x, y)| pm.pixel(*x, *y).unwrap().red() > 20).count();
        assert_eq!(lit(0, 0, 19, 200) + lit(272, 0, 300, 200) + lit(0, 0, 300, 9) + lit(0, 188, 300, 200), 0);
        assert_eq!(lit(20, 10, 24, 14), 0, "its corners are round");
        assert_eq!(lit(30, 20, 120, 40), 0, "its name is there");
        assert!(lit(150, 60, 260, 140) > 2000);
    }
}
