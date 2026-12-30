//! The piano at the foot of the window: played with the mouse, a finger or the
//! computer's keys, it plays and records what a MIDI keyboard would. While it
//! is open it follows the selection, and the keys of a MIDI keyboard light up.

use std::os::fd::BorrowedFd;

use lite_studio_core::edit;
use lite_studio_core::engine::{Arrangement, TrackConfig, PAD_KEY};
use lite_studio_core::keys::Msg;
use lite_studio_core::rec::Keys;
use lite_ui::app::Cx;
use lite_ui::canvas::fill_rrect;
use lite_ui::color::{fade, mix};
use lite_ui::geom::inside;
use lite_ui::i18n::t;
use lite_ui::pianokeys::{self, PianoKeys};
use lite_ui::{theme, Canvas, Text, Weight, R};

use crate::record::Input;
use crate::ui::{Build, Hit, Kind, Tone, At, Zone, P};
use crate::{Drag, Sel, Studio, V};

const PIANO_H: f32 = 138.0;
/// On the pages of the two synths it stays under what is being made: low, and smaller.
const LOW_H: f32 = 82.0;
const LOW_SIDE: f32 = 96.0;
/// As many octaves as fit, and wide keys rather than more.
const OCTAVES: i32 = 5;
/// The octave, the strength and the pedal, beside the keys.
const SIDE: f32 = 146.0;
/// The two rows of the computer's keys that play the pads, the lower one first: as they
/// lie, eight and eight.
const PAD_PLACES: [u32; 16] = [44, 45, 46, 47, 48, 49, 50, 51, 30, 31, 32, 33, 34, 35, 36, 37];
/// The Shift keys, the pedal while the piano is open.
const PEDAL: [u32; 2] = [42, 54];

pub struct Piano {
    pub open: bool,
    /// The lowest C.
    pub low: i32,
    /// How hard the computer's keys strike, 0 to 1.
    pub force: f64,
    /// The pedal, kept down by its button.
    pub sustain: bool,
    pedal: bool,
    /// What is held, and by which key of the computer; `None`: the pointer.
    held: Vec<(Option<u32>, u8)>,
    /// The track it is on was chosen by the selection, not by the track's R.
    pub follows: bool,
    /// Bits of the keys painted down.
    shown: u128,
    /// What is written on each key, by the layout in use.
    letters: Vec<(u32, String)>,
    /// The touchpad works while the keys are played: it rests again when this goes.
    awake: Option<Awake>,
}

/// A touchpad rests while someone types (sway's `dwt`), and playing the computer's
/// keys is typing to it: the pointer would stand still for as long as notes are held.
struct Awake;

impl Awake {
    /// `None`: there is no touchpad, or it never rests.
    fn new() -> Option<Awake> {
        let rests = lite_core::input::now().touchpad.is_some_and(|p| p.typing);
        (rests && lite_core::sway::run_checked("input type:touchpad dwt disabled")).then_some(Awake)
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // Unless Settings turned it off in the meantime.
        if lite_core::input::Input::load().typing != Some(false) {
            lite_core::sway::run_checked("input type:touchpad dwt enabled");
        }
    }
}

impl Default for Piano {
    fn default() -> Piano {
        Piano { open: false, low: 48, force: 0.8, sustain: false, pedal: false, held: Vec::new(), follows: false, shown: 0, letters: Vec::new(), awake: None }
    }
}

/// Where the pads stand: two rows of eight, the first pads below.
fn pad_rect(area: R, i: usize) -> R {
    let (w, h) = (area.2 / 8.0, area.3 / 2.0);
    (area.0 + (i % 8) as f32 * w, area.1 + (1 - i / 8) as f32 * h, w - 4.0, h - 4.0)
}

impl Studio {
    /// The pads that are played, when a drum kit is.
    fn kit(&self) -> Option<Vec<String>> {
        let p = self.played()?.1;
        let v = p.voices.first().filter(|v| v.kind == "drumkit")?;
        let pads = if v.pads.is_empty() { lite_studio_core::engine::default_pads() } else { v.pads.clone() };
        Some(pads.into_iter().take(16).map(|p| p.name).collect())
    }

    /// What the piano plays and where: the track, or `None` for what has no track in the
    /// arranger (a clip of the launcher).
    fn played(&self) -> Option<(Option<usize>, TrackConfig)> {
        if let Sel::Lch(..) = self.sel {
            if let Some(p) = self.pattern() {
                let v = p.voices.get(self.voice).or(p.voices.first())?.clone();
                return Some((None, TrackConfig { voices: vec![v], ..edit::emptied(p.clone()) }));
            }
        }
        let playable = |t: &usize| self.arr.tracks.get(*t).is_some_and(edit::is_played);
        let at = self.arr_clip().and_then(|c| edit::track_of(&self.arr, c)).filter(playable);
        let t = at.or(self.armed().map(|a| a.0).filter(playable)).or((0..self.arr.tracks.len()).find(playable));
        match t {
            Some(t) => Some((Some(t), self.hand(t)?)),
            None => Some((None, edit::emptied(edit::lead_pattern()))),
        }
    }

    /// The height it takes at the foot of the window.
    pub fn piano_h(&self) -> f32 {
        match self.piano.open {
            true if self.is_maker() => LOW_H,
            true => PIANO_H,
            false => 0.0,
        }
    }

    pub fn toggle_piano(&mut self, cx: &mut Cx<Self>) {
        self.release_all();
        self.piano.open = !self.piano.open;
        if self.piano.open {
            self.piano.letters = pianokeys::PLACES.iter().map(|p| p.0).chain(PAD_PLACES).map(|p| (p, cx.key_at(p).ch.map_or(String::new(), |c| c.to_uppercase().to_string()))).collect();
            // A microphone gives its place: one track is played at a time.
            if self.rec.on.is_none() && !self.armed().is_some_and(|a| a.1 == Input::Keyboard) {
                self.arm(0, None);
                self.piano.follows = true;
            }
        } else if self.piano.follows {
            self.arm(0, None);
        }
        self.wake_touchpad(true);
        self.relayout(cx);
    }

    /// The touchpad stays awake while the piano is open and the window has the keyboard.
    pub fn wake_touchpad(&mut self, focused: bool) {
        match self.piano.open && focused {
            true if self.piano.awake.is_none() => self.piano.awake = Awake::new(),
            true => {}
            false => self.piano.awake = None,
        }
    }

    /// The track that is played follows the selection. Called at every layout.
    pub fn follow_piano(&mut self) {
        if !self.piano.open || !self.piano.follows || self.rec.on.is_some() {
            return;
        }
        let Some((t, p)) = self.played() else { return };
        let id = t.map(|t| self.arr.tracks[t].id.clone());
        if self.rec.track.as_ref().map(|t| &t.0) != id.as_ref() {
            self.release_all();
        }
        self.rec.track = id.map(|id| (id, Input::Keyboard));
        if t.is_none() {
            // On a track of its own, with what the pattern has.
            let mut a = Arrangement { bpm: self.arr.bpm, ..edit::blank("") };
            edit::add_track(&mut a, "", p.clone());
            self.player.arm(&a, Some((0, Some(&p))), None);
            self.rec.play_on(&self.player, p);
        }
    }

    /// The keyboards play `msg`; the first one waits for the layout to choose the track.
    fn strike(&mut self, msg: Msg) {
        if self.rec.keys().is_none() {
            self.follow_arm();
        }
        if let Some(k) = self.rec.keys() {
            k.play(msg);
        }
    }

    fn press_note(&mut self, by: Option<u32>, key: i32, force: f64) {
        let Ok(key) = u8::try_from(key) else { return };
        if key > 127 {
            return;
        }
        self.release_note(by);
        self.piano.held.push((by, key));
        self.strike(Msg::On { key, vel: (force * 127.0).round().clamp(1.0, 127.0) as u8 });
    }

    fn release_note(&mut self, by: Option<u32>) {
        let Some(i) = self.piano.held.iter().position(|h| h.0 == by) else { return };
        let (_, key) = self.piano.held.remove(i);
        // Two keys of the computer can be the same note.
        if !self.piano.held.iter().any(|h| h.1 == key) {
            self.strike(Msg::Off { key });
        }
    }

    /// Nothing sounds on: another track, another window, the piano closed.
    pub fn release_all(&mut self) {
        self.piano.held.clear();
        self.piano.pedal = false;
        if let Some(k) = self.rec.keys() {
            k.play(Msg::Control { number: 123, value: 0 });
            if self.piano.sustain && self.piano.open {
                k.play(Msg::Control { number: 64, value: 127 });
            }
        }
    }

    fn hold_pedal(&mut self) {
        let down = self.piano.sustain || self.piano.pedal;
        self.strike(Msg::Control { number: 64, value: if down { 127 } else { 0 } });
    }

    pub fn toggle_sustain(&mut self, cx: &mut Cx<Self>) {
        self.piano.sustain = !self.piano.sustain;
        self.hold_pedal();
        self.relayout(cx);
    }

    pub fn move_octave(&mut self, cx: &mut Cx<Self>, by: i32) {
        self.release_all();
        if self.kit().is_some() {
            return;
        }
        self.piano.low = (self.piano.low + by * 12).clamp(12, 96);
        self.relayout(cx);
    }

    /// The arrows, while the piano is open.
    pub fn piano_arrow(&mut self, cx: &mut Cx<Self>, octave: i32, force: f64) {
        if octave != 0 {
            return self.move_octave(cx, octave);
        }
        let v = (self.piano.force + force).clamp(0.05, 1.0);
        self.turned(cx, P::KeysForce, v);
    }

    /// Someone is writing, or a list or a question is open: the keys are theirs.
    fn keys_are_taken(&self) -> bool {
        self.editing.is_some() || self.prompt.is_some() || self.ask.is_some() || self.search.focused || self.songs.focus.is_some() || self.select.is_some() || self.menu.is_some() || self.top.bar.menu_open() || self.board_writes()
    }

    pub fn on_place(&mut self, cx: &mut Cx<Self>, place: u32, down: bool) -> bool {
        if !down {
            if PEDAL.contains(&place) {
                self.piano.pedal = false;
                self.hold_pedal();
            } else {
                self.release_note(Some(place));
            }
            self.show_keys(cx);
            return true;
        }
        if !self.piano.open || self.keys_are_taken() || cx.modifiers().0 || cx.alt() {
            return false;
        }
        if PEDAL.contains(&place) {
            self.piano.pedal = true;
            self.hold_pedal();
            return true;
        }
        let key = match self.kit() {
            Some(pads) => PAD_PLACES.iter().position(|p| *p == place).filter(|i| *i < pads.len()).map(|i| PAD_KEY as i32 + i as i32),
            None => pianokeys::note_of(place).map(|n| self.piano.low + n),
        };
        // The other letters rest: none of them is a command while the piano is open.
        let Some(key) = key else { return self.kit().is_some() && pianokeys::note_of(place).is_some() };
        self.press_note(Some(place), key, self.piano.force);
        self.show_keys(cx);
        true
    }

    /* ── the pointer ── */

    fn piano_at(&self, x: f32, y: f32) -> Option<(i32, f32)> {
        let v = self.view(V::Piano);
        let area = v.placed(v.find(Hit::Piano)?);
        match self.kit() {
            Some(pads) => (0..pads.len()).find(|i| inside(pad_rect(area, *i), x, y)).map(|i| {
                let r = pad_rect(area, i);
                (PAD_KEY as i32 + i as i32, (0.4 + 0.6 * (y - r.1) / (r.3 * 0.8)).min(1.0))
            }),
            None => PianoKeys::fit(area, self.piano.low, OCTAVES).at(x, y),
        }
    }

    pub fn press_piano(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        if let Some((key, force)) = self.piano_at(x, y) {
            self.press_note(None, key, force as f64);
            self.drag = Some(Drag::Play);
            self.show_keys(cx);
        }
    }

    /// Sliding over the keys plays each one.
    pub fn slide_piano(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        let at = self.piano_at(x, y);
        let now = self.piano.held.iter().find(|h| h.0.is_none()).map(|h| h.1 as i32);
        if at.map(|a| a.0) != now {
            match at {
                Some((key, force)) => self.press_note(None, key, force as f64),
                None => self.release_note(None),
            }
            self.show_keys(cx);
        }
    }

    pub fn leave_piano(&mut self, cx: &mut Cx<Self>) {
        self.release_note(None);
        self.show_keys(cx);
    }

    /* ── what is seen ── */

    /// What wakes the window when a MIDI keyboard is played.
    pub fn piano_fd(&self) -> Option<BorrowedFd<'_>> {
        self.rec.keys().filter(|_| self.piano.open).map(Keys::fd)
    }

    /// Repaints the keys that went down or up since the last look.
    pub fn show_keys(&mut self, cx: &mut Cx<Self>) {
        if !self.piano.open {
            return;
        }
        let now = self.rec.keys().map_or(0, |k| k.sounding());
        let moved = now ^ self.piano.shown;
        if moved == 0 {
            return;
        }
        self.piano.shown = now;
        let v = self.view(V::Piano);
        let Some(area) = v.find(Hit::Piano).map(|i| v.placed(i)) else { return };
        let kit = self.kit().is_some();
        let keys = PianoKeys::fit(area, self.piano.low, OCTAVES);
        for k in (0..128).filter(|k| moved >> k & 1 == 1) {
            if kit {
                if let Some(i) = (k as usize).checked_sub(PAD_KEY as usize).filter(|i| *i < 16) {
                    self.mark(cx, pad_rect(area, i));
                }
            } else if (keys.low..=keys.high).contains(&k) {
                self.mark(cx, keys.rect(k));
            }
        }
    }

    pub fn build_piano(&mut self, area: R) {
        let mut b = Build::default();
        if self.is_maker() {
            b.icon((8.0, 8.0, 26.0, 26.0), Hit::KeysOctave(-1), "ui/chevron-left", false);
            b.text((34.0, 8.0, 26.0, 26.0), format!("C{}", self.piano.low / 12 - 1), 12.0, Tone::Fg, At::Center);
            b.icon((60.0, 8.0, 26.0, 26.0), Hit::KeysOctave(1), "ui/chevron-right", false);
            b.add((10.0, 42.0, 74.0, 26.0), Some(Hit::Sustain), Kind::Pad { label: t("plugin.studio.param.sustain").into(), on: self.piano.sustain });
            b.add((LOW_SIDE, 6.0, area.2 - LOW_SIDE - 8.0, area.3 - 12.0), Some(Hit::Piano), Kind::Piano);
            self.views[V::Piano as usize].set(area, (0.0, 0.0), (area.2, area.3), b.items);
            return;
        }
        let kit = self.kit().is_some();
        let name = match self.played() {
            Some((Some(t), _)) => self.arr.tracks[t].name.clone(),
            Some((None, p)) => p.voices.first().map_or(String::new(), |v| edit::kind_label(&v.kind).to_string()),
            None => String::new(),
        };
        b.text((12.0, 6.0, SIDE - 18.0, 20.0), name, 12.5, Tone::Fg, At::Left);
        if !kit {
            b.icon((8.0, 28.0, 28.0, 28.0), Hit::KeysOctave(-1), "ui/chevron-left", false);
            b.text((36.0, 28.0, 66.0, 28.0), format!("C{}", self.piano.low / 12 - 1), 12.0, Tone::Muted, At::Center);
            b.icon((102.0, 28.0, 28.0, 28.0), Hit::KeysOctave(1), "ui/chevron-right", false);
        }
        b.knob(10.0, 70.0, P::KeysForce, true);
        b.add((62.0, 82.0, 72.0, 28.0), Some(Hit::Sustain), Kind::Pad { label: t("plugin.studio.param.sustain").into(), on: self.piano.sustain });
        b.add((SIDE, 8.0, area.2 - SIDE - 8.0, area.3 - 14.0), Some(Hit::Piano), Kind::Piano);
        self.views[V::Piano as usize].set(area, (0.0, 0.0), (area.2, area.3), b.items);
        debug_assert!(self.view(V::Piano).zone_rect(Zone::Main) == area);
    }

    fn letter(&self, place: u32) -> &str {
        self.piano.letters.iter().find(|l| l.0 == place).map_or("", |l| &l.1)
    }

    pub fn paint_piano(&self, cv: &mut Canvas, text: &mut Text, r: R) {
        let down = |k: i32| self.piano.shown >> k & 1 == 1;
        if let Some(pads) = self.kit() {
            let th = theme::current();
            let (fg, accent, on) = (th.color("palette.text"), th.color("palette.accent"), th.color("palette.on_accent"));
            for (i, name) in pads.iter().enumerate() {
                let p = pad_rect(r, i);
                let lit = down(PAD_KEY as i32 + i as i32);
                fill_rrect(cv, p.0, p.1, p.2, p.3, 8.0, if lit { accent } else { fade(fg, 0.1) });
                let ink = if lit { on } else { fg };
                text.draw_fit(cv, name, p.0 + 8.0, p.1 + 18.0, 11.5, Weight::Medium, ink, p.2 - 12.0);
                if !self.compact() {
                    text.draw_fit(cv, self.letter(PAD_PLACES[i]), p.0 + 8.0, p.1 + p.3 - 8.0, 10.5, Weight::Mono, fade(ink, 0.6), p.2 - 12.0);
                }
            }
            return;
        }
        let label = |k: i32| match pianokeys::place_of(k - self.piano.low).map(|p| self.letter(p)).filter(|s| !s.is_empty() && !self.compact()) {
            Some(s) => s.to_string(),
            None if k % 12 == 0 => format!("C{}", k / 12 - 1),
            None => String::new(),
        };
        paint_keys(cv, text, &PianoKeys::fit(r, self.piano.low, OCTAVES), down, label);
    }
}

/// The keys light and dark as on a real piano, in a light theme and in a dark one.
/// Belongs in lite-ui's `PianoKeys::paint`: moves there when every app is built again.
fn paint_keys(cv: &mut Canvas, text: &mut Text, keys: &PianoKeys, down: impl Fn(i32) -> bool, label: impl Fn(i32) -> String) {
    let th = theme::current();
    let (accent, on, fg, panel) = (th.color("palette.accent"), th.color("palette.on_accent"), th.color("palette.text"), th.color("palette.panel"));
    let light = |c: lite_ui::tiny_skia::Color| c.red() * 0.3 + c.green() * 0.6 + c.blue() * 0.1;
    let (pale, deep) = if light(fg) > light(panel) { (mix(panel, fg, 0.92), mix(panel, fg, 0.04)) } else { (mix(panel, fg, 0.02), mix(panel, fg, 0.84)) };
    for black in [false, true] {
        for key in (keys.low..=keys.high).filter(|k| matches!(k.rem_euclid(12), 1 | 3 | 6 | 8 | 10) == black) {
            let r = keys.rect(key);
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let radius = th.round(if black { 5.0 } else { 7.0 });
            if black {
                // A line around it, so that it stands on the white ones.
                fill_rrect(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, radius + 1.0, panel);
            }
            let (ground, ink) = match (down(key), black) {
                (true, _) => (accent, on),
                (_, true) => (deep, pale),
                _ => (pale, deep),
            };
            fill_rrect(cv, r.0, r.1, r.2, r.3, radius, ground);
            let (s, size) = (label(key), if black { 10.0 } else { 11.5 });
            let w = text.width(&s, size, Weight::Medium);
            if !s.is_empty() && w <= r.2 {
                let low = if r.3 < 90.0 { 8.0 } else { 15.0 };
                text.draw(cv, &s, (r.0 + (r.2 - w) / 2.0).round(), (r.1 + r.3 - low).round(), size, Weight::Medium, fade(ink, 0.8));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pads_lie_as_the_keys_do() {
        let area = (100.0, 10.0, 400.0, 100.0);
        let (first, ninth, last) = (pad_rect(area, 0), pad_rect(area, 8), pad_rect(area, 15));
        assert!(first.1 > ninth.1 && first.0 == ninth.0);
        assert!(last.0 + last.2 <= 500.0 && first.1 + first.3 <= 110.0);
        let mut p = PAD_PLACES.to_vec();
        p.sort();
        p.dedup();
        assert_eq!(p.len(), 16);
    }
}
