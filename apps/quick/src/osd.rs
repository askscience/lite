//! What the sound and light keys do, and the small card that shows it: a glyph, a
//! level and its number over the windows for a moment.
//!
//! Messages (sway's bindings send them): `volume up|down|mute`, `mic mute`,
//! `brightness up|down`, `keyboard up|down` (the keys' own light). The card has a
//! surface only while it shows, takes no input and leaves the focus alone.

use std::time::{Duration, Instant};

use lite_core::system::Backlight;
use lite_core::theme::{c, fg};
use lite_core::bus;
use lite_sys::mixer::{Mixer, Target};
use lite_ui::app::{Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec};
use lite_ui::theme::line;
use lite_ui::{feedback, glass, icon, Canvas, Text, Weight};

const NAME: &str = "lite-quick-osd";
const W: f32 = 240.0;
const H: f32 = 52.0;
/// Room for the card's shadow.
const EDGE: f32 = 12.0;
const STAY: Duration = Duration::from_millis(1400);
/// How much a key moves the volume and the light, in percent.
const STEP: i32 = 5;

#[derive(Clone, PartialEq, Debug)]
struct Shown {
    icon: &'static str,
    percent: u32,
    /// Muted: the level is drawn as inactive.
    off: bool,
}

#[derive(Default)]
pub struct Osd {
    id: Option<Id>,
    shown: Option<Shown>,
    until: Option<Instant>,
}

/// `percent` after a key: on the steps of [`STEP`], never past 100 upwards (a level
/// already higher stays).
fn step(percent: u32, up: bool) -> u32 {
    let p = percent as i32;
    let to = if up { (p / STEP + 1) * STEP } else { (p + STEP - 1) / STEP * STEP - STEP };
    if up { to.min(p.max(100)) as u32 } else { to.max(0) as u32 }
}

fn volume(what: &str) -> Option<Shown> {
    let m = Mixer::open();
    let st = m.status();
    let n = st.current(Target::Sink)?;
    let mut n = n.clone();
    match what {
        "mute" => {
            m.set_mute(Target::Sink, &n, !n.muted).ok()?;
            n.muted = !n.muted;
        }
        "up" | "down" => {
            let to = step(n.volume, what == "up");
            m.set_volume(Target::Sink, &n, to).ok()?;
            if n.muted && what == "up" {
                m.set_mute(Target::Sink, &n, false).ok()?;
                n.muted = false;
            }
            n.volume = to;
        }
        _ => return None,
    }
    bus::status_changed();
    Some(Shown { icon: n.icon(Target::Sink), percent: n.volume, off: n.muted })
}

fn microphone(what: &str) -> Option<Shown> {
    let m = Mixer::open();
    let st = m.status();
    let mut n = st.current(Target::Source)?.clone();
    if what != "mute" {
        return None;
    }
    m.set_mute(Target::Source, &n, !n.muted).ok()?;
    n.muted = !n.muted;
    Some(Shown { icon: n.icon(Target::Source), percent: n.volume, off: n.muted })
}

/// A round step, or the light's own smallest one when that is bigger: every press of
/// a key changes something.
fn light_step(now: f32, finest: f32, up: bool) -> f32 {
    let to = step((now * 100.0).round() as u32, up) as f32 / 100.0;
    if up { to.max(now + finest) } else { to.min(now - finest) }.clamp(0.0, 1.0)
}

fn light(b: Option<Backlight>, icon: &'static str, what: &str) -> Option<Shown> {
    let b = b?;
    if !matches!(what, "up" | "down") {
        return None;
    }
    b.set(light_step(b.get(), b.finest(), what == "up"));
    // As it is now: a coarse light has fewer steps than we asked for.
    Some(Shown { icon, percent: (b.get() * 100.0).round() as u32, off: false })
}

impl Osd {
    /// Whether `msg` was one of ours.
    pub fn message<A: App>(&mut self, cx: &mut Cx<A>, msg: &str) -> bool {
        let (verb, what) = msg.split_once(' ').unwrap_or((msg, ""));
        let what = what.trim();
        let shown = match verb {
            "volume" => volume(what),
            "mic" => microphone(what),
            "brightness" => light(Backlight::find(), "ui/brightness", what),
            "keyboard" => light(Backlight::keyboard(), "ui/keyboard", what),
            _ => return false,
        };
        if let Some(s) = shown {
            self.show(cx, s);
        }
        true
    }

    fn show<A: App>(&mut self, cx: &mut Cx<A>, s: Shown) {
        self.until = Some(Instant::now() + STAY);
        if self.shown.as_ref() == Some(&s) && self.id.is_some() {
            return;
        }
        self.shown = Some(s);
        match self.id.filter(|id| cx.exists(*id)) {
            Some(id) => cx.mark(id),
            None => {
                let (w, h) = (line(W) + 2.0 * EDGE, line(H) + 2.0 * EDGE);
                let id = cx.create(LayerSpec {
                    layer: Layer::Overlay,
                    namespace: NAME,
                    anchor: Anchor::Bottom,
                    size: (w as u32, h as u32),
                    // Over the dock, wherever it is.
                    exclusive: -1,
                    margin: (0, 0, 96, 0),
                    keyboard: KeyboardInteractivity::None,
                });
                // Clicks go to what is under it.
                cx.set_input_region(id, Some((0.0, 0.0, 0.0, 0.0)));
                self.id = Some(id);
            }
        }
    }

    pub fn is(&self, id: Id) -> bool {
        self.id == Some(id)
    }

    pub fn tick<A: App>(&mut self, cx: &mut Cx<A>) {
        if self.until.is_some_and(|t| Instant::now() >= t) {
            self.until = None;
            self.shown = None;
            if let Some(id) = self.id.take() {
                cx.destroy(id);
            }
        }
    }

    pub fn wake_in(&self) -> Option<Duration> {
        self.until.map(|t| t.saturating_duration_since(Instant::now()))
    }

    pub fn paint(&self, cv: &mut Canvas, text: &mut Text) {
        let Some(s) = &self.shown else { return };
        let r = (EDGE, EDGE, cv.width() as f32 - 2.0 * EDGE, cv.height() as f32 - 2.0 * EDGE);
        glass::card(cv, glass::Kind::Menu, r, 16.0, c("panel.card"));
        let cy = r.1 + r.3 / 2.0;
        icon::draw(cv, s.icon, r.0 + 26.0, cy, 20.0, if s.off { c("palette.muted") } else { fg() });
        let num = format!("{}%", s.percent);
        let room = text.width("100%", 13.0, Weight::Medium);
        let end = r.0 + r.2 - 16.0;
        text.draw_right(cv, &num, end, (cy + 4.5).round(), 13.0, Weight::Medium, if s.off { c("palette.muted") } else { fg() });
        let x = r.0 + 46.0;
        feedback::progress(cv, (x, cy - 3.0, end - room - 12.0 - x, 6.0), s.percent as f32 / 100.0, s.off);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_move_on_round_steps_within_the_range() {
        assert_eq!([step(0, true), step(42, true), step(45, true), step(98, true), step(100, true)], [5, 45, 50, 100, 100]);
        assert_eq!([step(0, false), step(3, false), step(42, false), step(45, false), step(100, false)], [0, 0, 40, 40, 95]);
        // A volume already past 100 is not pulled down by "up".
        assert_eq!((step(130, true), step(130, false)), (130, 125));
    }

    #[test]
    fn a_coarse_light_moves_by_its_own_steps() {
        let third = 1.0 / 3.0;
        assert_eq!((light_step(third, third, true) * 3.0).round(), 2.0);
        assert_eq!((light_step(third, third, false) * 3.0).round(), 0.0);
        assert_eq!((light_step(0.0, third, false), light_step(1.0, third, true)), (0.0, 1.0));
        // A fine one keeps to round numbers.
        assert_eq!((light_step(0.42, 0.001, true), light_step(0.42, 0.001, false)), (0.45, 0.40));
    }
}
