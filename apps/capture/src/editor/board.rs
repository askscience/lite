//! The editor as widgets of a board ([`lite_ui::loom`]): the timeline and one panel stand
//! on widgets of the window as they are, the rest is drawn by [`crate::face`]. Every
//! change is a step one can go back to.

use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_capture_core::editor::ops;
use lite_capture_core::editor::project::Project;
use lite_ui::loom::{AMBER, BLUE, CORAL, GREEN, PINK, TEAL, VIOLET};
use lite_ui::{video, Text, R};
use serde_json::Value;

use super::input::EXPORTS;
use super::side::SPEEDS;
use super::track::Lay;
use super::{t, Ed, Editor, Sec, Side, N};

/// Steps kept.
const MOST: usize = 40;
/// The same change again within this time stays one step.
const TOGETHER: Duration = Duration::from_secs(3);

pub struct Step {
    pub name: String,
    pub hue: u32,
    p: Arc<Project>,
    at: Instant,
}

/// What the editor remembers on a board.
#[derive(Default)]
pub struct Board {
    pub steps: Vec<Step>,
    pub cur: usize,
    /// What the change under way is called.
    pub doing: Option<(&'static str, u32)>,
    /// A step gone back to is no new one.
    travels: bool,
    /// A speed under the pointer.
    speed: Option<u8>,
}

/// The name of a change.
fn called(op: &Value) -> (&'static str, u32) {
    let key = |k: &str| op.get(k).is_some();
    match op["op"].as_str().unwrap_or("") {
        "set_fx" if ["brightness", "contrast", "saturation", "gamma", "temperature", "lut"].iter().any(|k| key(k)) => ("plugin.capture.insp.color", PINK),
        "set_fx" if ["gain_db", "denoise"].iter().any(|k| key(k)) => ("plugin.capture.insp.audio", GREEN),
        "set_fx" => ("plugin.capture.insp.effects", PINK),
        "set_clip" if key("speed") => ("plugin.capture.editor.speed", AMBER),
        "set_clip" if key("volume") => ("plugin.capture.editor.volume", GREEN),
        "set_clip" if key("rect") => ("plugin.capture.editor.place", PINK),
        "set_clip" if key("opacity") => ("plugin.capture.editor.opacity", PINK),
        "add_key" | "delete_key" => ("plugin.capture.insp.motion", PINK),
        "normalize" | "duck" => ("plugin.capture.insp.audio", GREEN),
        "add_transition" | "set_transition" | "delete_transition" => ("plugin.capture.insp.transitions", AMBER),
        "add_caption" | "update_caption" | "delete_caption" => ("plugin.capture.editor.caption", VIOLET),
        "add_overlay" | "update_overlay" | "delete_overlay" => ("plugin.capture.editor.graphic", VIOLET),
        "delete_clip" | "ripple_delete" | "cut_ranges" => ("plugin.capture.editor.delete", CORAL),
        "insert_media" => ("plugin.capture.editor.media", BLUE),
        "duplicate" => ("plugin.capture.insp.duplicate", AMBER),
        "set_track" | "add_track" | "delete_track" => ("lite.capture.timeline", BLUE),
        _ => ("plugin.capture.insp.clip", AMBER),
    }
}

impl Editor {
    /// The editor stands on a board from now on.
    pub fn on_board(&mut self) {
        if self.board.is_none() {
            let first = Step { name: self.p.title.clone(), hue: BLUE, p: self.p.clone(), at: Instant::now() };
            self.board = Some(Board { steps: vec![first], ..Board::default() });
            // The widgets have something to show from the start.
            if self.sel.is_empty() {
                self.sel.extend(self.under_playhead());
            }
        }
    }

    /// The clip of the picture seen now.
    fn under_playhead(&self) -> Option<String> {
        let now = self.player.time();
        let on = |t: &str| self.p.clips.iter().find(|c| c.track == t && !c.ghost && now >= c.at && now < c.end());
        self.p.tracks.iter().filter(|t| t.kind == "video").find_map(|t| on(&t.id)).map(|c| c.id.clone())
    }

    pub(super) fn doing(&mut self, list: &[Value]) {
        if let (Some(b), Some(op)) = (&mut self.board, list.first()) {
            b.doing = Some(called(op));
        }
    }

    pub(super) fn named(&mut self, name: &'static str, hue: u32) {
        if let Some(b) = &mut self.board {
            b.doing.get_or_insert((name, hue));
        }
    }

    /// The project changed: a step more, after the one looked at.
    pub(super) fn stepped(&mut self) {
        let p = self.p.clone();
        let Some(b) = &mut self.board else { return };
        let doing = b.doing.take();
        if std::mem::take(&mut b.travels) {
            return;
        }
        let name = doing.map_or(p.title.as_str(), |d| t(d.0)).to_string();
        let hue = doing.map_or(BLUE, |d| d.1);
        b.steps.truncate(b.cur + 1);
        let now = Instant::now();
        match b.steps.last_mut() {
            Some(s) if b.cur > 0 && s.name == name && now.duration_since(s.at) < TOGETHER => (s.p, s.at) = (p, now),
            _ => {
                b.steps.push(Step { name, hue, p, at: now });
                if b.steps.len() > MOST {
                    b.steps.remove(1);
                }
            }
        }
        b.cur = b.steps.len() - 1;
    }

    /// The project as it was at step `i`.
    pub fn go_step(&mut self, i: usize) {
        let Some(p) = self.board.as_ref().filter(|b| b.cur != i).and_then(|b| b.steps.get(i)).map(|s| s.p.clone()) else { return };
        let done = ops::change(&self.home, &self.p.id, move |q| {
            let (id, revision) = (std::mem::take(&mut q.id), q.revision);
            *q = Project { id, revision, ..(*p).clone() };
            Ok(Vec::<String>::new())
        });
        match done {
            Ok((p, _)) => {
                if let Some(b) = &mut self.board {
                    (b.travels, b.cur) = (true, i);
                }
                self.adopt(Some(p));
            }
            Err(e) => self.say(&e, true),
        }
    }

    /// Undo on a board goes to the step before; false: there is none.
    pub(super) fn step_back(&mut self) -> bool {
        let Some(b) = &mut self.board else { return false };
        match b.cur.checked_sub(1) {
            Some(i) => {
                self.go_step(i);
                true
            }
            None => {
                b.travels = true;
                false
            }
        }
    }

    /// Puts the picture, the timeline and a panel on their widgets. `big`: the timeline
    /// has the room for its ruler and the tools of the tracks.
    pub fn lay_board(&mut self, text: &Text, view: R, line: R, big: bool, panel: Option<(R, Side, Option<&'static [Sec]>)>) {
        self.fit |= self.lay.bare == big;
        self.lay = Lay { stage_box: view, stage: video::fit(view, self.p.width, self.p.height), transport: view, time: view, tl: line, bare: !big, tools: true, ..Lay::default() };
        if let Some((r, side, only)) = panel {
            if self.side != side || self.only != only {
                self.col.scroll.reset();
            }
            (self.side, self.only, self.lay.side) = (side, only, r);
        }
        let head: f32 = if big { 156.0 } else { 104.0 };
        self.place_tracks(head.min(line.2 * 0.3), if big { 24.0 } else { 0.0 });
        self.lay_out_side(text);
    }

    // ---------- what the widgets show ----------

    /// The selected clip: its name, its length, whether it is a picture, its speed (0 to 1
    /// along [`SPEEDS`]) when it can have one.
    pub fn chosen_clip(&self) -> Option<(String, f64, bool, Option<(String, f32)>)> {
        let c = self.clip(self.sel.last()?)?;
        let m = self.p.media(&c.media)?;
        let video = self.p.track(&c.track).is_some_and(|t| t.kind == "video");
        let last = (SPEEDS.len() - 1) as f32;
        let speed = (c.hold <= 0.0 && m.info.kind != "image").then(|| match self.board.as_ref().and_then(|b| b.speed) {
            Some(i) => (SPEEDS[i as usize], i as f32 / last),
            None => (c.speed, SPEEDS.iter().position(|v| *v >= c.speed - 1e-6).unwrap_or(SPEEDS.len() - 1) as f32 / last),
        });
        Some((m.label.clone(), c.len(), video, speed.map(|(v, at)| (format!("{v}\u{00d7}"), at))))
    }

    /// Whether what is selected is a caption or a graphic.
    pub fn chosen_words(&self) -> bool {
        self.sel.last().is_some_and(|s| self.clip(s).is_none())
    }

    /// A number of the selected clip: its name, how it is written, 0 to 1 of its way.
    pub fn number_now(&self, n: N) -> Option<(&'static str, String, f32)> {
        let c = self.clip(self.sel.last()?)?;
        let v = match n.prop() {
            Some(prop) => c.value_at(prop, self.inside(c), n.base(c)),
            None => n.base(c),
        };
        let v = self.held.filter(|h| h.0 == n).map_or(v, |h| h.1);
        Some(n.shown(v))
    }

    /// The caption seen now, else the selected one.
    pub fn caption_now(&self) -> Option<&str> {
        let now = self.player.time();
        let c = self.p.captions.iter().find(|c| now >= c.at && now < c.at + c.dur).or_else(|| self.p.captions.iter().find(|c| self.sel.contains(&c.id)))?;
        Some(&c.text)
    }

    pub fn exported(&self) -> Option<f32> {
        self.export.as_ref().filter(|_| self.exporting()).map(|e| e.job().progress)
    }

    /// What can be exported.
    pub fn presets(&self) -> impl Iterator<Item = (u8, &'static str)> {
        EXPORTS.iter().enumerate().map(|(i, (_, name))| (i as u8, t(name)))
    }

    pub(super) fn export_as(&mut self, i: u8) {
        if let Some((id, _)) = EXPORTS.get(i as usize) {
            self.start_export(id);
        }
    }

    // ---------- sliders of the widgets ----------

    /// The number `n` is held at `part` of its way.
    pub fn slide_part(&mut self, n: N, part: f32) {
        self.held = Some((n, n.at(part.clamp(0.0, 1.0))));
    }

    /// The speed is held at `part` of its way, or let go.
    pub fn slide_speed(&mut self, part: f32, done: bool, text: &Text) {
        let i = (part.clamp(0.0, 1.0) * (SPEEDS.len() - 1) as f32).round() as u8;
        if let Some(b) = &mut self.board {
            b.speed = (!done).then_some(i);
        }
        if done {
            self.press(Ed::Speed(i), 0.0, 0.0, text);
        }
    }
}

/// The color of a track on a board.
pub fn hue(kind: &str, i: usize, first: bool) -> u32 {
    match kind {
        "audio" if first => GREEN,
        "audio" => VIOLET,
        "captions" => AMBER,
        "overlay" => PINK,
        _ if first || i == 0 => BLUE,
        _ => TEAL,
    }
}
