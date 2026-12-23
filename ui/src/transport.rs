//! The control bar of something that plays: play and pause, the time, a seek
//! bar, the length, the sound button and a volume slider. One line, for a video
//! or a sound in a preview; what does not fit in the width goes (first the
//! slider, then the length). The app keeps the state and hit-tests the parts:
//!
//! ```ignore
//! let p = transport::place(&text, bar, state.duration, true);
//! transport::paint(cv, &mut text, &p, &state, |part| fades.get(part));
//! if inside(p.seek, x, y) { engine.seek(state.duration * transport::frac(p.seek, x) as f64) }
//! ```

use crate::button::IconButton;
use crate::canvas::{fill_circle, fill_rrect};
use crate::geom::R;
use crate::text::{Metrics, Text, Weight};
use crate::theme;
use crate::{waveform, widgets, Canvas};

/// The bar's height.
pub const H: f32 = 44.0;
const BUTTON: f32 = 32.0;
const TIME: f32 = 12.0;
/// The seek bar is easy to hit: this tall around its 4 px line.
const SEEK_H: f32 = 24.0;
const VOLUME_W: f32 = 76.0;

/// What the bar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Transport {
    pub playing: bool,
    pub position: f64,
    /// 0 when it is not known (then there is no seeking).
    pub duration: f64,
    pub muted: bool,
    pub volume: f32,
}

impl Transport {
    fn frac(&self) -> f32 {
        if self.duration > 0.0 {
            (self.position / self.duration).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Play,
    Seek,
    Mute,
    Volume,
}

/// Where the parts go; one that does not fit has no width.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Parts {
    pub bar: R,
    pub play: R,
    pub time: R,
    pub seek: R,
    pub length: R,
    pub mute: R,
    pub volume: R,
}

impl Parts {
    pub fn get(&self, p: Part) -> R {
        match p {
            Part::Play => self.play,
            Part::Seek => self.seek,
            Part::Mute => self.mute,
            Part::Volume => self.volume,
        }
    }

    /// The parts that show, for the app's hit list.
    pub fn hits(&self) -> impl Iterator<Item = (R, Part)> + '_ {
        [Part::Play, Part::Seek, Part::Mute, Part::Volume].into_iter().map(|p| (self.get(p), p)).filter(|(r, _)| r.2 > 0.0)
    }
}

/// "0:07", "12:34", "1:02:03".
pub fn clock(secs: f64) -> String {
    let s = if secs.is_finite() { secs.max(0.0) as u64 } else { 0 };
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Lays the bar out in `r`. `sound`: it has any (the sound button and slider).
pub fn place(text: &impl Metrics, r: R, duration: f64, sound: bool) -> Parts {
    let cy = r.1 + r.3 / 2.0;
    let button = |x: f32| (x, (cy - BUTTON / 2.0).round(), BUTTON, BUTTON);
    let mut p = Parts { bar: r, play: button(r.0), ..Parts::default() };
    let mut right = r.0 + r.2;
    if sound {
        if r.2 >= 420.0 {
            p.volume = (right - VOLUME_W, cy - SEEK_H / 2.0, VOLUME_W, SEEK_H);
            right = p.volume.0 - 2.0;
        }
        p.mute = button(right - BUTTON);
        right = p.mute.0 - 4.0;
    }
    // As wide as the longest time: the bar does not move while it plays.
    let longest: String = clock(duration.max(0.0)).chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
    let tw = text.width(&longest, TIME, Weight::Regular).ceil();
    let line = |x: f32| (x, cy - 8.0, tw, 16.0);
    let mut left = p.play.0 + BUTTON + 6.0;
    p.time = line(left);
    left += tw + 10.0;
    if duration > 0.0 {
        if r.2 >= 260.0 {
            p.length = line(right - tw - 4.0);
            right = p.length.0 - 10.0;
        }
        p.seek = (left, cy - SEEK_H / 2.0, (right - left).max(0.0), SEEK_H);
    }
    p
}

/// How far along a bar `x` is, 0 to 1.
pub fn frac(bar: R, x: f32) -> f32 {
    ((x - bar.0) / bar.2.max(1.0)).clamp(0.0, 1.0)
}

/// Paints the bar. `hover` gives each part's hover (0 to 1; the seek bar shows
/// its knob then).
pub fn paint(cv: &mut Canvas, text: &mut Text, p: &Parts, s: &Transport, hover: impl Fn(Part) -> f32) {
    if !cv.visible(p.bar.0, p.bar.1, p.bar.2, p.bar.3) {
        return;
    }
    let th = theme::current();
    let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
    IconButton::new(if s.playing { "ui/pause" } else { "ui/play" }).size(20.0).color(fg).paint(cv, p.play, hover(Part::Play));
    let base = |r: R| (r.1 + r.3 / 2.0 + TIME * 0.36).round();
    text.draw(cv, &clock(s.position), p.time.0, base(p.time), TIME, Weight::Regular, muted);
    if p.length.2 > 0.0 {
        text.draw_right(cv, &clock(s.duration), p.length.0 + p.length.2, base(p.length), TIME, Weight::Regular, muted);
    }
    if p.seek.2 > 8.0 {
        let b = p.seek;
        let (cy, k) = (b.1 + b.3 / 2.0, s.frac());
        crate::access::add(cv, b, || crate::access::Info::new(crate::access::Role::Slider, "").value(k));
        fill_rrect(cv, b.0, cy - 2.0, b.2, 4.0, 2.0, th.color("control.slider_track"));
        if k > 0.0 {
            fill_rrect(cv, b.0, cy - 2.0, (b.2 * k).max(4.0), 4.0, 2.0, accent);
        }
        let h = hover(Part::Seek);
        if h > 0.0 {
            fill_circle(cv, b.0 + b.2 * k, cy, 6.0 * h, accent);
        }
    }
    if p.mute.2 > 0.0 {
        let off = s.muted || s.volume <= 0.0;
        IconButton::new(if off { "hud/volume-muted" } else { "ui/volume" }).size(18.0).color(if off { muted } else { fg }).paint(cv, p.mute, hover(Part::Mute));
    }
    if p.volume.2 > 0.0 {
        let v = p.volume;
        widgets::slider(cv, v.0 + 8.0, v.0 + v.2 - 8.0, v.1 + v.3 / 2.0, if s.muted { 0.0 } else { s.volume }, !s.muted);
    }
}

/// A sound's waveform as its seek bar: what was played in the accent.
pub fn paint_wave(cv: &mut Canvas, r: R, min: &[i8], max: &[i8], s: &Transport) {
    waveform::paint(cv, r, min, max, 0..min.len().min(max.len()), Some(s.frac()), None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks() {
        assert_eq!(clock(7.9), "0:07");
        assert_eq!(clock(754.0), "12:34");
        assert_eq!(clock(3723.0), "1:02:03");
        assert_eq!(clock(f64::NAN), "0:00");
    }

    #[test]
    fn the_parts_never_overlap_and_the_slider_goes_first() {
        let text = Text::new();
        for w in [180.0f32, 260.0, 300.0, 420.0, 900.0] {
            let p = place(&text, (10.0, 0.0, w, H), 200.0, true);
            assert_eq!(p.volume.2 > 0.0, w >= 420.0, "{w}");
            let row: Vec<R> = [p.play, p.time, p.seek, p.length, p.mute, p.volume].into_iter().filter(|r| r.2 > 0.0).collect();
            for k in row.windows(2) {
                assert!(k[0].0 + k[0].2 <= k[1].0 + 0.01, "{w}: {k:?}");
            }
            let last = row.last().unwrap();
            assert!(last.0 + last.2 <= 10.0 + w + 0.01);
        }
        // Of unknown length, or without sound.
        let p = place(&text, (0.0, 0.0, 500.0, H), 0.0, false);
        assert!(p.seek.2 == 0.0 && p.mute.2 == 0.0 && p.play.2 > 0.0);
    }

    #[test]
    fn along_the_bar() {
        assert_eq!(frac((100.0, 0.0, 200.0, 24.0), 150.0), 0.25);
        assert_eq!(frac((100.0, 0.0, 200.0, 24.0), 20.0), 0.0);
        assert_eq!(frac((100.0, 0.0, 200.0, 24.0), 900.0), 1.0);
    }
}
