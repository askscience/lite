//! The tones of a page from one hue: the page and its second tone, text, muted text,
//! the accent and what stands on it, the key button.
//!
//! A [`Tint`] is a hue and how strong it is. It comes from a picture
//! ([`Tint::of_picture`]: a cover, a photo, an article's picture), from a color the app
//! has for what it shows ([`Tint::of_color`]) or is the app's own ([`Tint::new`]). The
//! app gives it to its window and nothing more:
//!
//! ```ignore
//! cx.set_tint(id, Some(Tint::new(262.0, 0.07)));   // or None: the theme's own colors
//! ```
//!
//! While that window is painted, [`crate::theme::current`] is the theme in these tones,
//! so every control, dialog and menu, the window's ground and its buttons take them. An
//! app that has no picture or color to show (a settings window, a word processor) sets
//! none and keeps the theme's page and accent.
//!
//! How much of the hue shows is the person's choice, `style.content_color`: `full`,
//! `soft` or `grey`. What they set in a theme of their own (an accent, a page color) is
//! never changed ([`crate::theme::Theme::sets`]).
//!
//! `grey` is the light choice, for slow machines and for who wants no colors: plain greys
//! ([`Palette::grey`]), and nothing that costs (gradients, pictures going over to the
//! page, colors taken from them, blur) is done at all. [`grey`] tells a part of lite-ui
//! that draws such things.

use resvg::tiny_skia::{Color, Pixmap};

use crate::color::{mix_ok, oklch, to_oklab, to_oklch};

/// The words of `style.content_color`.
pub const STRENGTHS: &[&str] = &["full", "soft", "grey"];

/// The share of the chroma a word of [`STRENGTHS`] keeps.
pub fn strength(word: &str) -> f32 {
    match word {
        "grey" => 0.0,
        "soft" => 0.45,
        _ => 1.0,
    }
}

/// Whether the person chose plain greys (`style.content_color`): draw nothing that costs.
pub fn grey() -> bool {
    crate::theme::base().content_color() <= 0.0
}

/// The strongest chroma a page takes, whatever the picture.
pub const STRONGEST: f32 = 0.05;
/// The share of a picture's or a color's own chroma that goes into a page.
const SHARE: f32 = 0.68;

/// A hue (degrees, OKLCH) and its chroma.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tint {
    pub hue: f32,
    pub chroma: f32,
}

/// The colors of a page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub page: Color,
    /// The page's second tone: the top of a head, the bar of a scrolled page, menus.
    pub tone: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub on_accent: Color,
    /// The key button and its icon.
    pub key: Color,
    pub on_key: Color,
    dark: bool,
}

impl Palette {
    /// Plain greys, with an accent that is replaced by the theme's own.
    pub fn grey(dark: bool) -> Palette {
        let g = |v: u8| Color::from_rgba8(v, v, v, 255);
        let (page, tone, text, muted, key, on_key) =
            if dark { (g(0x1e), g(0x2a), g(0xff), g(0xb4), g(0xff), g(0x1e)) } else { (g(0xf2), g(0xe4), g(0x1a), g(0x5c), g(0x1e), g(0xff)) };
        Palette { page, tone, text, muted, accent: text, on_accent: page, key, on_key, dark }
    }

    /// The keys of the theme's palette they stand for.
    pub(crate) fn keys(&self) -> [(&'static str, Color); 11] {
        let under = if self.dark { mix_ok(self.page, Color::BLACK, 0.12) } else { mix_ok(self.page, self.tone, 0.25) };
        [
            ("palette.background", under),
            ("palette.panel", self.page),
            ("palette.field", mix_ok(self.page, self.tone, 0.4)),
            ("palette.tone", self.tone),
            ("palette.text", self.text),
            ("palette.muted", self.muted),
            ("palette.faint", mix_ok(self.muted, self.page, 0.12)),
            ("palette.accent", self.accent),
            ("palette.on_accent", self.on_accent),
            ("palette.key", self.key),
            ("palette.on_key", self.on_key),
        ]
    }
}

impl Tint {
    pub const fn new(hue: f32, chroma: f32) -> Tint {
        Tint { hue, chroma }
    }

    /// The tint of a color: of a calendar, a note, a person. A grey gives a grey page.
    pub fn of_color(c: Color) -> Tint {
        let (_, chroma, hue) = to_oklch(c);
        Tint { hue: hue.round(), chroma: tidy(chroma * SHARE) }
    }

    /// The tint of a picture: the hue that most of its colored pixels are near, each
    /// counting for as much as it is colored. Looks at a few thousand pixels, so call it
    /// where the picture is decoded.
    pub fn of_picture(pm: &Pixmap) -> Tint {
        const BINS: usize = 36;
        const SAMPLES: usize = 4096;
        let px = pm.data().as_chunks::<4>().0;
        // An odd step, so the picture's columns do not line up with it.
        let step = (px.len() / SAMPLES).max(1) | 1;
        let (mut bins, mut seen, mut n) = ([0.0f32; BINS], Vec::with_capacity(SAMPLES + 1), 0usize);
        for p in px.iter().step_by(step).filter(|p| p[3] >= 128) {
            n += 1;
            let a = p[3] as f32;
            let of = |v: u8| (v as f32 / a).min(1.0);
            let Some(c) = Color::from_rgba(of(p[0]), of(p[1]), of(p[2]), 1.0) else { continue };
            let [_, x, y] = to_oklab(c);
            let chroma = (x * x + y * y).sqrt();
            // Near grey says nothing about the hue.
            if chroma < 0.02 {
                continue;
            }
            let hue = y.atan2(x).to_degrees().rem_euclid(360.0);
            bins[(hue / 360.0 * BINS as f32) as usize % BINS] += chroma;
            seen.push((hue, chroma));
        }
        // A picture with next to no color: a grey page.
        if seen.len() * 50 < n.max(1) {
            return Tint { hue: 250.0, chroma: 0.0 };
        }
        let around = |i: usize| bins[i] + 0.8 * (bins[(i + 1) % BINS] + bins[(i + BINS - 1) % BINS]) + 0.4 * (bins[(i + 2) % BINS] + bins[(i + BINS - 2) % BINS]);
        let best = (0..BINS).max_by(|&a, &b| around(a).total_cmp(&around(b))).unwrap_or(0);
        let middle = (best as f32 + 0.5) * 360.0 / BINS as f32;
        let (mut off, mut sum, mut square) = (0.0, 0.0, 0.0);
        for (hue, chroma) in seen {
            let d = (hue - middle + 180.0).rem_euclid(360.0) - 180.0;
            if d.abs() < 30.0 {
                off += d * chroma;
                square += chroma * chroma;
                sum += chroma;
            }
        }
        let sum = sum.max(1e-6);
        Tint { hue: (middle + off / sum).rem_euclid(360.0).round(), chroma: tidy(square / sum * SHARE) }
    }

    /// The colors of a page of this tint, in a dark or a light theme, with `k` of its
    /// chroma ([`strength`]).
    pub fn palette(&self, dark: bool, k: f32) -> Palette {
        let (h, c) = (self.hue, self.chroma.min(STRONGEST) * k);
        if dark {
            Palette {
                page: oklch(0.215, c * 0.45 + 0.012, h),
                tone: oklch(0.31, c * 0.95 + 0.012, h),
                text: oklch(0.96, 0.008, h),
                muted: oklch(0.77, c * 0.35 + 0.012, h),
                accent: oklch(0.82, c * 1.25 + 0.02, h),
                on_accent: oklch(0.2, 0.03, h),
                key: Color::WHITE,
                on_key: Color::from_rgba8(0x16, 0x18, 0x1f, 255),
                dark,
            }
        } else {
            Palette {
                page: oklch(0.972, c * 0.16 + 0.003, h),
                tone: oklch(0.895, c * 0.75 + 0.006, h),
                text: oklch(0.24, 0.02, h),
                muted: oklch(0.47, c * 0.4 + 0.012, h),
                accent: oklch(0.5, c * 1.5 + 0.03, h),
                on_accent: Color::WHITE,
                key: oklch(0.27, c * 0.6 + 0.02, h),
                on_key: Color::WHITE,
                dark,
            }
        }
    }
}

/// Chroma in whole thousandths, at most [`STRONGEST`]: two pictures that look the same
/// give the same tones, which are then made once.
fn tidy(c: f32) -> f32 {
    (c.min(STRONGEST) * 1000.0).round() / 1000.0
}

/// The fill and the mark of something with a color of its own on a page (an event of a
/// calendar, a tag): a translucent wash and the solid strip beside it.
pub fn wash(c: Color) -> (Color, Color) {
    let (_, chroma, h) = to_oklch(c);
    let k = (chroma / 0.13).min(1.0);
    (crate::color::fade(oklch(0.6, 0.12 * k, h), 0.22), oklch(0.68, 0.13 * k, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{contrast, over};

    fn plain(c: Color) -> Pixmap {
        let mut pm = Pixmap::new(40, 40).unwrap();
        pm.fill(c);
        pm
    }

    #[test]
    fn a_picture_gives_its_hue() {
        let red = Tint::of_picture(&plain(Color::from_rgba8(200, 60, 50, 255)));
        assert!((red.hue - 27.0).abs() < 8.0, "{red:?}");
        assert_eq!(red.chroma, STRONGEST);
        let grey = Tint::of_picture(&plain(Color::from_rgba8(120, 120, 120, 255)));
        assert_eq!(grey.chroma, 0.0);
        // A small sign on a large sky: the sky decides.
        let mut pm = plain(Color::from_rgba8(110, 160, 210, 255));
        for p in pm.data_mut()[..40 * 4 * 6].as_chunks_mut::<4>().0 {
            *p = [220, 40, 40, 255];
        }
        assert!((Tint::of_picture(&pm).hue - 250.0).abs() < 15.0);
    }

    #[test]
    fn every_hue_can_be_read() {
        for dark in [true, false] {
            for k in [1.0, 0.45, 0.0] {
                for h in (0..360).step_by(15) {
                    let p = Tint::new(h as f32, STRONGEST).palette(dark, k);
                    let lift = if dark { Color::WHITE } else { Color::BLACK };
                    let soft = over(p.page, crate::color::fade(lift, if dark { 0.12 } else { 0.1 }));
                    for (what, ink, ground) in [
                        ("text", p.text, p.page),
                        ("text on the tone", p.text, p.tone),
                        ("muted", p.muted, p.page),
                        ("muted on the tone", p.muted, p.tone),
                        ("muted on a chosen row", p.muted, soft),
                        ("accent", p.accent, p.page),
                        ("on the accent", p.on_accent, p.accent),
                        ("key", p.on_key, p.key),
                    ] {
                        let c = contrast(ink, ground);
                        assert!(c >= 4.5, "{what} at {h}, dark {dark}, {k}: {c}");
                    }
                }
            }
        }
    }
}
