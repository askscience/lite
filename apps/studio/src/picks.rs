//! Several clips or notes at once: the rectangle that selects them, and what is done to
//! them together. The selected clip (`Studio::sel`) and the selected note stay what the
//! panels show; the others of the group are here, and count only while the selected one
//! is among them, so that selecting something else lets the group go.

use lite_studio_core::edit;
use lite_studio_core::pick::{self, Copied, Was};
use lite_ui::app::Cx;
use lite_ui::marquee::{self, Marquee};

use crate::ui::Zone;
use crate::{Drag, Sel, Studio, V};

/// The longest pattern: what is pasted makes a shorter one grow up to it.
const LONGEST: u32 = 64;

#[derive(Default)]
pub struct Picks {
    /// Clips of the arrangement, by uid.
    pub clips: Vec<u32>,
    /// Notes of the selected voice, by place.
    pub notes: Vec<usize>,
    /// Where the text that comes from the clipboard goes.
    paste: Option<To>,
    /// What was copied, where there is no clipboard to ask.
    kept: String,
}

/// Where a paste goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum To {
    /// After what is selected; with nothing selected notes go where they were, clips
    /// at the playhead.
    After,
    /// On the selected clip: from a place on, in steps, or where they were.
    Notes(Option<f64>),
    Clips { beat: f64, track: usize },
}

/// A rectangle being drawn over the arranger or the piano roll.
#[derive(Clone, Debug)]
pub struct Drawn {
    pub v: V,
    pub m: Marquee,
    /// The pointer on the window: past an edge the view moves.
    at: (f32, f32),
    /// The view is at its end: nothing moves until the pointer does.
    still: bool,
    add: bool,
    clips: Vec<u32>,
    notes: Vec<usize>,
    /// The place and row that take a note when it was only a click.
    empty: Option<(f64, i32)>,
}

impl Studio {
    /* ── what is selected ── */

    pub fn picked_clips(&self) -> Vec<u32> {
        let Some(uid) = self.arr_clip().map(|c| c.uid) else { return Vec::new() };
        if self.picks.clips.contains(&uid) {
            return self.picks.clips.iter().copied().filter(|u| pick::clip_at(&self.arr, *u).is_some()).collect();
        }
        vec![uid]
    }

    pub fn picked_notes(&self) -> Vec<usize> {
        let n = self.voice().map_or(0, |v| v.notes.len());
        let Some(i) = self.note.filter(|i| *i < n) else { return Vec::new() };
        if self.picks.notes.contains(&i) {
            return self.picks.notes.iter().copied().filter(|i| *i < n).collect();
        }
        vec![i]
    }

    /// What the frames are painted around: under the rectangle, what it touches.
    pub fn framed_clips(&self) -> Vec<u32> {
        match &self.drag {
            Some(Drag::Marquee(d)) if d.v == V::Arr => self.picks.clips.clone(),
            _ => self.picked_clips(),
        }
    }

    pub fn framed_notes(&self) -> Vec<usize> {
        match &self.drag {
            Some(Drag::Marquee(d)) if d.v == V::Detail => self.picks.notes.clone(),
            _ => self.picked_notes(),
        }
    }

    /// Exactly these clips; the last one is what the panels show.
    pub fn pick_clips(&mut self, cx: &mut Cx<Self>, which: Vec<u32>) {
        let keep = self.arr_clip().map(|c| c.uid).filter(|u| which.contains(u));
        let sel = keep.or(which.last().copied()).and_then(|u| pick::clip_at(&self.arr, u));
        self.picks.clips = which;
        self.select_clip(cx, sel.map_or(Sel::None, Sel::Arr));
    }

    pub fn pick_notes(&mut self, cx: &mut Cx<Self>, which: Vec<usize>) {
        self.note = self.note.filter(|i| which.contains(i)).or(which.last().copied());
        self.in_editor = true;
        self.picks.notes = which;
        self.mark(cx, self.view(V::Detail).area);
    }

    /// In or out of the group.
    pub fn turn_clip(&mut self, cx: &mut Cx<Self>, uid: u32) {
        let which = marquee::picked(&self.picked_clips(), &[uid], true);
        self.pick_clips(cx, which);
    }

    pub fn turn_note(&mut self, cx: &mut Cx<Self>, i: usize) {
        let which = marquee::picked(&self.picked_notes(), &[i], true);
        self.pick_notes(cx, which);
    }

    pub fn pick_all(&mut self, cx: &mut Cx<Self>) {
        if self.editor_has_keys() {
            if self.is_roll() {
                let steps = self.pattern().map_or(16, |p| p.steps);
                self.with_voice(|v| edit::own_notes(v, steps));
                let n = self.voice().map_or(0, |v| v.notes.len());
                self.pick_notes(cx, (0..n).collect());
            }
        } else if self.shows_arranger() {
            let all = self.arr.clips.iter().map(|c| c.uid).collect();
            self.pick_clips(cx, all);
        }
    }

    /* ── the rectangle ── */

    /// Begins on empty ground. `empty`: where a plain click writes a note.
    pub fn press_marquee(&mut self, cx: &mut Cx<Self>, v: V, at: (f32, f32), empty: Option<(f64, i32)>) {
        let (ctrl, shift) = cx.modifiers();
        let add = ctrl || shift;
        let (lx, ly) = self.view(v).local(Zone::Main, at.0, at.1);
        let (clips, notes) = if v == V::Arr { (self.picked_clips(), Vec::new()) } else { (Vec::new(), self.picked_notes()) };
        // Under the rectangle the group is what it touches, and at first what there was.
        if v == V::Arr {
            self.picks.clips = if add { clips.clone() } else { Vec::new() };
        } else {
            self.picks.notes = notes.clone();
        }
        self.drag = Some(Drag::Marquee(Box::new(Drawn { v, m: Marquee::press(lx, ly), at, still: false, add, clips, notes, empty })));
    }

    /// The pointer moved, or the view under it did.
    pub fn draw_marquee(&mut self, cx: &mut Cx<Self>, d: &mut Drawn, x: f32, y: f32) {
        (d.at, d.still) = ((x, y), false);
        let (lx, ly) = self.view(d.v).local(Zone::Main, x, y);
        if !d.m.drag(lx, ly) {
            return;
        }
        if d.v == V::Arr {
            let touched: Vec<u32> = self
                .view(V::Arr)
                .items
                .iter()
                .filter_map(|i| match i.kind {
                    crate::ui::Kind::Clip(n) if d.m.touches(i.r) => self.arr.clips.get(n as usize).map(|c| c.uid),
                    _ => None,
                })
                .collect();
            self.picks.clips = marquee::picked(&d.clips, &touched, d.add);
        } else {
            let r = self.roll();
            let touched: Vec<usize> = self.roll_notes().iter().enumerate().filter(|(_, n)| d.m.touches(r.rect(n))).map(|(i, _)| i).collect();
            self.picks.notes = marquee::picked(&d.notes, &touched, d.add);
        }
        self.mark(cx, self.view(d.v).area);
    }

    /// How far the view moves in this frame, when the pointer is at its edge.
    fn marquee_pull(&self) -> Option<(V, (f32, f32))> {
        let Some(Drag::Marquee(d)) = &self.drag else { return None };
        let by = marquee::pull(self.view(d.v).zone_rect(Zone::Main), d.at.0, d.at.1);
        (d.m.is_drawn() && !d.still && by != (0.0, 0.0)).then_some((d.v, by))
    }

    pub fn marquee_runs(&self) -> bool {
        self.marquee_pull().is_some()
    }

    pub fn marquee_tick(&mut self, cx: &mut Cx<Self>) {
        let Some((v, by)) = self.marquee_pull() else { return };
        let view = &mut self.views[v as usize];
        let (ox, oy) = (view.sx.offset(), view.sy.offset());
        view.sx.jump(ox + by.0);
        view.sy.jump(oy + by.1);
        let still = (view.sx.offset(), view.sy.offset()) == (ox, oy);
        if let Some(Drag::Marquee(mut d)) = self.drag.take() {
            let (x, y) = d.at;
            self.draw_marquee(cx, &mut d, x, y);
            d.still = still;
            self.drag = Some(Drag::Marquee(d));
        }
        self.mark(cx, self.view(v).area);
    }

    /// Let go: the group is made, or it was a click.
    pub fn drop_marquee(&mut self, cx: &mut Cx<Self>, d: Drawn) {
        if d.v == V::Arr {
            let which = if d.m.is_drawn() || d.add { std::mem::take(&mut self.picks.clips) } else { Vec::new() };
            return self.pick_clips(cx, which);
        }
        if d.m.is_drawn() {
            let which = std::mem::take(&mut self.picks.notes);
            return self.pick_notes(cx, which);
        }
        // A click beside a group lets it go; else it writes a note.
        match d.empty {
            Some((step, pitch)) if !d.add && d.notes.len() < 2 => self.write_note(cx, step, pitch),
            _ if !d.add => self.pick_notes(cx, Vec::new()),
            _ => {}
        }
    }

    pub fn marquee_rect(&self, v: V) -> Option<&Marquee> {
        match &self.drag {
            Some(Drag::Marquee(d)) if d.v == v => Some(&d.m),
            _ => None,
        }
    }

    /* ── together ── */

    /// Where the clips of the group are, for a move.
    pub fn clips_were(&self) -> Vec<Was> {
        let of = |u: u32| {
            let c = &self.arr.clips[pick::clip_at(&self.arr, u)?];
            Some((u, c.start, edit::track_of(&self.arr, c)?))
        };
        self.picked_clips().into_iter().filter_map(of).collect()
    }

    /// Copies of the group on the same places, selected: a move takes them away.
    pub fn double_clips(&mut self) {
        let which = self.picked_clips();
        let mut new = Vec::new();
        for u in which {
            let Some(i) = pick::clip_at(&self.arr, u) else { continue };
            self.next_uid += 1;
            new.push(self.next_uid);
            let c = lite_studio_core::engine::ArrangementClip { uid: self.next_uid, ..self.arr.clips[i].clone() };
            if self.sel == Sel::Arr(i) {
                self.sel = Sel::Arr(self.arr.clips.len());
            }
            self.arr.clips.push(c);
        }
        self.picks.clips = new;
    }

    /// The moved group stays where it was put: the others make room.
    pub fn settle_group(&mut self, cx: &mut Cx<Self>) {
        let (shown, which) = (self.arr_clip().map(|c| c.uid), self.picked_clips());
        pick::settle_clips(&mut self.arr, &which, &self.lens, &mut self.next_uid);
        self.sel = shown.and_then(|u| pick::clip_at(&self.arr, u)).map_or(Sel::None, Sel::Arr);
        self.changed(cx);
    }

    pub fn delete_group(&mut self, cx: &mut Cx<Self>) {
        let which = self.picked_clips();
        pick::delete_clips(&mut self.arr, &which);
        self.sel = Sel::None;
        self.changed(cx);
    }

    pub fn duplicate_group(&mut self, cx: &mut Cx<Self>) {
        let which = self.picked_clips();
        let new = pick::duplicate_clips(&mut self.arr, &which, &self.lens, &mut self.next_uid);
        if !new.is_empty() {
            self.pick_clips(cx, new);
            self.changed(cx);
        }
    }

    pub fn delete_picked_notes(&mut self, cx: &mut Cx<Self>) {
        let (which, steps) = (self.picked_notes(), self.pattern().map_or(16, |p| p.steps));
        self.with_voice(|v| pick::delete_notes(v, &which, steps));
        (self.hover_cell, self.note) = (None, None);
        self.changed(cx);
    }

    /// The arrows: a step, a pitch.
    pub fn nudge_notes(&mut self, cx: &mut Cx<Self>, by: (f64, i32)) {
        let (which, steps, os) = (self.picked_notes(), self.pattern().map_or(16, |p| p.steps), self.octave_steps());
        let Some(v) = self.voice() else { return };
        let before: Vec<_> = which.iter().map(|i| (*i, v.notes[*i].clone())).collect();
        self.with_voice(|v| {
            pick::move_notes(v, &before, by, steps, os);
            edit::rhythm_from_notes(v, steps);
        });
        self.changed(cx);
        if by.1 != 0 {
            if let Some(row) = self.note.and_then(|i| self.voice().and_then(|v| Some(self.pitch_of(v, v.notes.get(i)?)))) {
                self.hear_row(row);
            }
        }
    }

    /* ── the clipboard ── */

    /// The notes of the selected voice: those selected, or all of them.
    pub fn copy_notes(&mut self, all: bool) {
        let which = self.picked_notes();
        let Some(p) = self.pattern() else { return };
        let notes = pick::copy_notes(p, self.voice, (!all && !which.is_empty()).then_some(&which[..]));
        if !notes.is_empty() {
            self.put(Copied::Notes(notes));
        }
    }

    pub fn copy(&mut self) {
        if self.editor_has_keys() || matches!(self.sel, Sel::Lch(..)) {
            return self.copy_notes(false);
        }
        let clips = pick::copy_clips(&self.arr, &self.picked_clips());
        if !clips.is_empty() {
            self.put(Copied::Clips(clips));
        }
    }

    pub fn cut_picked(&mut self, cx: &mut Cx<Self>) {
        if self.editor_has_keys() {
            if !self.picked_notes().is_empty() {
                self.copy_notes(false);
                self.delete_picked_notes(cx);
            }
        } else if matches!(self.sel, Sel::Arr(_)) {
            self.copy();
            self.delete_selected(cx);
        }
    }

    fn put(&mut self, c: Copied) {
        let s = c.text();
        match self.clipboard() {
            Some(c) => c.set(s),
            None => self.picks.kept = s,
        }
    }

    /// What another program has comes later, through [`Studio::pasted`].
    pub fn paste(&mut self, cx: &mut Cx<Self>, to: To) {
        let s = match self.clipboard().map(|c| c.request()) {
            Some(Some(s)) => s,
            Some(None) => {
                self.picks.paste = Some(to);
                return;
            }
            None => self.picks.kept.clone(),
        };
        self.paste_text(cx, to, &s);
    }

    pub fn pasted(&mut self, cx: &mut Cx<Self>, s: &str) {
        if let Some(to) = self.picks.paste.take() {
            self.paste_text(cx, to, s);
        }
    }

    fn paste_text(&mut self, cx: &mut Cx<Self>, to: To, s: &str) {
        match (Copied::read(s), to) {
            (Some(Copied::Notes(n)), To::After) => {
                let at = self.notes_end();
                self.put_notes(cx, &n, at);
            }
            (Some(Copied::Notes(n)), To::Notes(at)) => self.put_notes(cx, &n, at),
            // Of a copied clip, its notes.
            (Some(Copied::Clips(c)), To::Notes(at)) => {
                let n = c.first().map(|c| pick::copy_notes(&c.clip.pattern, 0, None)).unwrap_or_default();
                self.put_notes(cx, &n, at);
            }
            (Some(Copied::Clips(c)), To::After) => {
                let was = self.clips_were();
                let end = was.iter().filter_map(|w| Some(w.1 + self.clip_beats(&self.arr.clips[pick::clip_at(&self.arr, w.0)?]))).fold(0.0, f64::max);
                let (beat, track) = match was.iter().map(|w| w.2).min() {
                    Some(t) => (end, t),
                    None => (self.playhead_beat(), 0),
                };
                self.put_clips(cx, &c, beat, track);
            }
            (Some(Copied::Clips(c)), To::Clips { beat, track }) => self.put_clips(cx, &c, beat, track),
            _ => {}
        }
    }

    /// Where the selected notes end, in steps.
    fn notes_end(&self) -> Option<f64> {
        let v = self.voice()?;
        self.picked_notes().iter().map(|i| v.notes[*i].at() + v.notes[*i].steps()).max_by(f64::total_cmp)
    }

    fn put_notes(&mut self, cx: &mut Cx<Self>, notes: &[pick::CopiedNote], at: Option<f64>) {
        let (voice, unit) = (self.voice, self.unit());
        let mut new = Vec::new();
        self.with_pattern(|p| new = pick::paste_notes(p, voice, notes, at, unit, LONGEST));
        self.note = None;
        if self.is_roll() && !new.is_empty() {
            self.pick_notes(cx, new);
            self.show_notes();
        }
        self.changed(cx);
    }

    fn put_clips(&mut self, cx: &mut Cx<Self>, clips: &[pick::CopiedClip], beat: f64, track: usize) {
        let new = pick::paste_clips(&mut self.arr, clips, beat, track, &self.lens, &mut self.next_uid);
        if !new.is_empty() {
            self.changed(cx);
            self.pick_clips(cx, new);
        }
    }

    /// The selected notes again, right after themselves.
    pub fn duplicate_notes(&mut self, cx: &mut Cx<Self>) {
        let (which, at) = (self.picked_notes(), self.notes_end());
        let Some(p) = self.pattern().filter(|_| !which.is_empty()) else { return };
        let notes = pick::copy_notes(p, self.voice, Some(&which));
        self.put_notes(cx, &notes, at);
    }
}
