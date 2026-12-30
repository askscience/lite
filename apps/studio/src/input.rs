//! Pointer and keys. A press either acts at once (`Studio::press`) or starts
//! a drag: knobs and faders turn, clips move, stretch and copy, notes and
//! steps are drawn, modules are wired. Playback follows a knob while it
//! turns, and an edited clip when it is let go.

use std::time::{Duration, Instant};

use lite_studio_core::dsp::fx::EQ_KEYS;
use lite_studio_core::dsp::sample;
use lite_studio_core::edit;
use lite_studio_core::pick;
use lite_studio_core::engine::{AutomationPoint, NoteOverride, TrackConfig, BUS};
use lite_ui::app::{Cx, Id, Pointer, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use lite_ui::dialog::DialogEvent;
use lite_ui::fader;
use lite_ui::field::FieldEvent;
use lite_ui::geom::{inside, inflate};
use lite_ui::keys::{code, Key};
use lite_ui::menu::{Click, ContextMenu, Entry, Item as MenuItem, Menu};
use lite_ui::{i18n, pianoroll};

use crate::paint::dial_of;
use crate::picks::To;
use crate::maker::G;
use crate::ui::*;
use crate::{Body, Browse, Drag, Page, Pane, Sel, Studio, Tab, BAR, V, VIEWS};

const DOUBLE: Duration = Duration::from_millis(400);
/// Pixels before a press on a clip is a drag.
const SLOP: f32 = 4.0;

const PLAY: u32 = 1;
const ADD_CLIP: u32 = 90;
const SPLIT_HERE: u32 = 2;
const DUPLICATE: u32 = 3;
const DELETE_CLIP: u32 = 4;
const TO_LAUNCHER: u32 = 5;
const TO_ARRANGER: u32 = 6;
const RENAME: u32 = 7;
const REMOVE_TRACK: u32 = 8;
const DELETE_NOTE: u32 = 9;
const SAVE: u32 = 10;
const BROWSER: u32 = 11;
const RENAME_LOOP: u32 = 12;
const GROUP: u32 = 91;
const SEND_PRE: u32 = 92;
const SEND_REMOVE: u32 = 93;
const MOD_REMOVE: u32 = 94;
const SLICE: u32 = 95;
const REMOVE_LOOP: u32 = 13;
const OWN_SOUND: u32 = 14;
const TRACK_SOUND: u32 = 15;
const COPY: u32 = 20;
const CUT: u32 = 21;
const PASTE_CLIPS: u32 = 22;
const COPY_NOTES: u32 = 23;
const WRITE_FX: u32 = 96;
const PASTE_NOTES: u32 = 24;
const PASTE_HERE: u32 = 25;
const SELECT_ALL: u32 = 26;

fn t(k: &'static str) -> &'static str {
    i18n::t(k)
}

impl Studio {
    /// Views laid out for what the project is now.
    pub fn fresh(&mut self) {
        if self.stale {
            self.stale = false;
            self.layout();
        }
    }

    /// Lays out at the next frame, repainting one view.
    fn relayout_view(&mut self, cx: &mut Cx<Self>, v: V) {
        self.stale = true;
        self.mark(cx, self.view(v).area);
    }

    /// The view and the item under a point, the topmost view first.
    fn item_at(&self, x: f32, y: f32) -> Option<(V, Hit)> {
        let stacked = self.panes.is_stacked();
        for v in VIEWS.into_iter().rev() {
            if stacked && v != V::Piano && Studio::pane_of(v) != self.panes.top() {
                continue;
            }
            let view = self.view(v);
            if view.is_shown() && inside(view.area, x, y) {
                return view.at(x, y).and_then(|i| i.hit).map(|h| (v, h));
            }
        }
        None
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if self.prompt.is_some() || self.ask.is_some() {
            let (ok, no) = self.ask.as_ref().map(|a| (a.0.ok_r, a.0.cancel_r)).or(self.prompt.as_ref().map(|p| (p.ok_r, p.cancel_r)))?;
            return if self.save_first_rect(&self.text.borrow()).is_some_and(|r| inside(r, x, y)) {
                Some(Hit::SaveFirst)
            } else if inside(ok, x, y) {
                Some(Hit::Yes)
            } else {
                inside(no, x, y).then_some(Hit::No)
            };
        }
        if let Some((_, m)) = &self.select {
            return (0..m.items.len()).find(|i| m.row_rect(*i).is_some_and(|r| inside(r, x, y))).map(|i| Hit::Row(i as u16 | 0x8000));
        }
        if self.top.bar.menu_open() {
            return self.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| Hit::MoreRow(i as u8));
        }
        if self.on_board {
            return self.item_at(x, y).map(|(_, h)| h);
        }
        if let Some((_, h)) = self.top.hits().find(|(r, _)| inside(*r, x, y)) {
            return Some(h.unwrap_or(Hit::More));
        }
        if y < BAR || y >= self.h - crate::FOOTER {
            return self.bar_items.iter().rev().find(|i| i.hit.is_some() && inside(i.r, x, y)).and_then(|i| i.hit);
        }
        self.item_at(x, y).map(|(_, h)| h)
    }

    pub fn mark_hit(&self, cx: &mut Cx<Self>, h: Hit) {
        let r = match h {
            Hit::SaveFirst => self.save_first_rect(&self.text.borrow()),
            Hit::Yes => self.ask.as_ref().map(|a| a.0.ok_r).or(self.prompt.as_ref().map(|p| p.ok_r)),
            Hit::No => self.ask.as_ref().map(|a| a.0.cancel_r).or(self.prompt.as_ref().map(|p| p.cancel_r)),
            Hit::Row(i) if i & 0x8000 != 0 => self.select.as_ref().and_then(|(_, m)| m.row_rect((i & 0x7fff) as usize)),
            Hit::MoreRow(i) => self.top.bar.menu_rows().find(|(_, j)| *j == i as usize).map(|(r, _)| r),
            Hit::More => self.top.bar.more,
            // Whole canvases show their own hover, cell by cell.
            Hit::Steps | Hit::Roll | Hit::Keys | Hit::Piano | Hit::Canvas | Hit::Ruler | Hit::Lane(_) | Hit::AutoLane(..) => None,
            h => self.hit_rect(h),
        };
        if let Some(r) = r {
            self.mark(cx, r);
        }
    }

    fn hover(&mut self, cx: &mut Cx<Self>, h: Option<Hit>) {
        for k in self.fx.hover(h) {
            self.mark_hit(cx, k);
        }
        self.start_fades();
        // What it is, in the footer.
        let said = match h {
            Some(Hit::Knob(p) | Hit::Fader(p)) => self.say_value(p),
            Some(h) => self.name(h),
            None => String::new(),
        };
        if said != self.readout && self.drag.is_none() {
            self.set_readout(cx, said);
        }
    }

    pub fn set_readout(&mut self, cx: &mut Cx<Self>, s: String) {
        self.readout = s;
        if let Some(r) = self.say_rect() {
            cx.mark_area(self.win, r);
        } else if !self.compact() {
            let x = self.words_x();
            self.mark(cx, (x, self.h - crate::FOOTER, self.w - x, crate::FOOTER));
        }
    }

    pub fn say_value(&self, p: P) -> String {
        let v = self.value(p);
        let value = match p {
            P::Level(_) | P::LaunchLevel(_) | P::Master | P::ReverbLevel | P::DelayLevel => format!("{} dB", fader::label(v as f32)),
            _ => self.written(p, v),
        };
        i18n::tf("plugin.studio.readout.param", &[("label", &self.spec(p).label), ("value", &value)])
    }

    /// The step or the note under the pointer.
    fn hover_cell(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        if self.page != Page::Editor || self.panes.is_stacked() && self.panes.top() != Pane::Detail {
            return None;
        }
        let v = self.view(V::Detail);
        if !v.is_shown() || !inside(v.zone_rect(Zone::Main), x, y) {
            return None;
        }
        let (lx, ly) = v.local(Zone::Main, x, y);
        if self.is_roll() {
            return match self.roll_at(&self.roll_notes(), lx, ly) {
                Some(pianoroll::Hit::Note(i) | pianoroll::Hit::End(i)) => Some((i, usize::MAX)),
                _ => None,
            };
        }
        self.pattern().and_then(|_| self.grid().at(lx, ly))
    }

    fn mark_cell(&self, cx: &mut Cx<Self>, c: (usize, usize)) {
        let v = self.view(V::Detail);
        let r = if c.1 == usize::MAX { self.roll_notes().get(c.0).map(|n| self.roll().rect(n)) } else { Some(self.grid().rect(c.0, c.1)) };
        let o = v.origin(Zone::Main);
        if let Some(r) = r.and_then(|r| cut((r.0 + o.0, r.1 + o.1, r.2, r.3), v.zone_rect(Zone::Main))) {
            self.mark(cx, r);
        }
    }

    pub fn on_pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if self.face_pointer(cx, &ev) {
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if self.drag.is_some() {
                    return self.dragged(cx, x, y);
                }
                if let Some(m) = &mut self.menu {
                    if m.pointer(&*self.text.borrow(), x, y) {
                        let a = m.area();
                        self.mark(cx, a);
                    }
                    return;
                }
                self.fresh();
                let h = self.hit_at(x, y);
                self.hover(cx, h);
                self.aim_cut(cx, h, x, y);
                let c = if self.select.is_none() && self.ask.is_none() && self.prompt.is_none() { self.hover_cell(x, y) } else { None };
                if c != self.hover_cell {
                    for c in [self.hover_cell, c].into_iter().flatten() {
                        self.mark_cell(cx, c);
                    }
                    self.hover_cell = c;
                }
            }
            Pointer::Leave => {
                self.hover(cx, None);
                if let Some(c) = self.hover_cell.take() {
                    self.mark_cell(cx, c);
                }
            }
            Pointer::Scroll { dy } => self.scrolled(cx, dy),
            Pointer::Press { button: BTN_LEFT, x, y } => {
                self.fresh();
                self.pressed(cx, id, x, y);
            }
            Pointer::Press { button: BTN_MIDDLE, x, y } if self.drag.is_none() => {
                self.fresh();
                if self.ask.is_none() && self.prompt.is_none() {
                    if let Some(v) = self.view_at(x, y) {
                        self.close_popups(cx);
                        self.drag = Some(Drag::Pan { v, at: (x, y) });
                    }
                }
            }
            Pointer::Release { button: BTN_MIDDLE, .. } => {
                if matches!(self.drag, Some(Drag::Pan { .. })) {
                    self.drag = None;
                }
            }
            Pointer::Release { button: BTN_LEFT, x, y } => self.released(cx, x, y),
            Pointer::Release { button: BTN_RIGHT, x, y } => {
                self.fresh();
                if self.ask.is_none() && self.prompt.is_none() {
                    self.context(cx, x, y);
                }
            }
            _ => {}
        }
    }

    fn scrolled(&mut self, cx: &mut Cx<Self>, dy: f32) {
        self.fresh();
        let Some((_, x, y)) = cx.pointer() else { return };
        if let Some((_, m)) = &mut self.select {
            if m.scroll(dy) {
                let r = inflate(m.rect, 16.0);
                self.mark(cx, r);
            }
            return;
        }
        if self.top.bar.menu_open() {
            if self.top.bar.scroll_menu(dy) {
                cx.mark(self.win);
            }
            return;
        }
        if self.menu.is_some() || self.ask.is_some() || self.prompt.is_some() {
            return;
        }
        let (ctrl, shift) = cx.modifiers();
        // A long text scrolls first, while it is the one being written.
        if let Some(a) = self.songs.focus.filter(|a| self.hit_at(x, y) == Some(Hit::Write(*a))) {
            if self.songs.area(a).scroll_by(dy) {
                return self.mark_area_text(cx, a);
            }
        }
        let stacked = self.panes.is_stacked();
        let Some(v) = VIEWS.into_iter().rev().find(|v| (!stacked || Studio::pane_of(*v) == self.panes.top()) && self.view(*v).is_shown() && inside(self.view(*v).area, x, y)) else { return };
        if ctrl {
            // Ctrl and the wheel: zoom the timeline, turn a knob.
            if v == V::Arr {
                return self.zoom(cx, if dy < 0.0 { 1.2 } else { 1.0 / 1.2 }, Some(x));
            }
            if let Some(Hit::Knob(p)) = self.view(v).at(x, y).and_then(|i| i.hit) {
                let spec = self.spec(p);
                let mut d = dial_of(&spec, self.value(p));
                if d.wheel(dy, shift) {
                    self.turned(cx, p, undial(&d, spec.log));
                    self.settled(cx, p);
                }
            }
            return;
        }
        let view = &mut self.views[v as usize];
        // Wide things go sideways with a plain wheel, the rest up and down.
        let wide = v == V::Strip || v == V::Detail && self.page != Page::Editor;
        let across = shift != wide || !view.sy.scrolls();
        let moved = if across { view.sx.by(dy) } else { view.sy.by(dy) };
        if moved {
            self.mark_view(cx, v);
        }
    }

    /* ── press ── */

    fn close_popups(&mut self, cx: &mut Cx<Self>) -> bool {
        let any = self.select.take().is_some() | self.menu.take().is_some() | self.top.bar.close_menu().is_some();
        if any {
            cx.mark(self.win);
        }
        any
    }

    fn pressed(&mut self, cx: &mut Cx<Self>, id: Id, x: f32, y: f32) {
        if let Some(m) = &mut self.menu {
            let click = m.click(&*self.text.borrow(), x, y);
            match click {
                Click::Item(i) => {
                    self.menu = None;
                    cx.mark(self.win);
                    self.menu_item(cx, i);
                }
                Click::Outside => {
                    self.menu = None;
                    cx.mark(self.win);
                }
                Click::Inside => cx.mark(self.win),
            }
            return;
        }
        if let Some((s, m)) = &self.select {
            let s = *s;
            let row = (0..m.items.len()).find(|i| m.row_rect(*i).is_some_and(|r| inside(r, x, y)));
            let kept = row.is_none() && m.contains(x, y);
            if !kept {
                self.select = None;
                cx.mark(self.win);
            }
            if let Some(i) = row {
                self.chose(cx, s, i);
            }
            return;
        }
        if self.top.bar.menu_open() {
            let pages = self.pages();
            let fill = self.fill(&pages);
            let pick = self.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).and_then(|(_, i)| self.top.menu_action(&fill, i));
            self.top.bar.close_menu();
            cx.mark(self.win);
            if let Some(h) = pick {
                self.press(cx, h, x, y);
            }
            return;
        }
        if self.ask.is_some() {
            if let Some(h) = self.hit_at(x, y) {
                self.press(cx, h, x, y);
            }
            return;
        }
        if let Some(p) = &mut self.prompt {
            let e = p.press(&self.text.borrow(), x, y);
            return self.prompt_event(cx, e);
        }
        let hit = self.hit_at(x, y);
        // Pressing elsewhere takes in what was being typed.
        if self.editing.as_ref().is_some_and(|(f, _)| hit != Some(Hit::Field(*f))) {
            self.commit_field(cx);
            self.fresh();
        }
        if self.search.focused && hit != Some(Hit::Field(F::Search)) {
            self.search.focused = false;
            self.mark(cx, self.view(V::Browser).area);
            self.mark(cx, self.view(V::Sounds).area);
        }
        if self.songs.focus.is_some_and(|a| hit != Some(Hit::Write(a))) {
            self.song_focus(cx, None);
        }
        // The browser floats while wide: a press beside it closes it.
        if self.browser_open && !self.on_board && !self.panes.is_stacked() && !inside(self.view(V::Browser).area, x, y) && y > BAR {
            self.close_browser(cx);
            self.fresh();
        }
        let Some(h) = hit else {
            if !self.on_board && (y < BAR || y >= self.h - crate::FOOTER) {
                cx.begin_move(id);
            } else if let Some(v) = self.view_at(x, y) {
                if v == V::Arr && !self.panes.is_stacked() && inside(self.view(v).zone_rect(Zone::Main), x, y) {
                    (self.in_editor, self.note) = (false, None);
                    return self.press_marquee(cx, v, (x, y), None);
                }
                // Beside the notes too: the pattern may be narrower than the page.
                if self.beside_roll(x, y) && !self.panes.is_stacked() {
                    self.in_editor = true;
                    return self.press_marquee(cx, v, (x, y), None);
                }
                self.drag = Some(Drag::Pan { v, at: (x, y) });
            }
            return;
        };
        match self.item_at(x, y).map(|(v, _)| v) {
            Some(V::Detail) => self.in_editor = self.page == Page::Editor,
            Some(V::Arr | V::Lch | V::Head | V::Sounds | V::Build | V::Foot) => (self.in_editor, self.note) = (false, None),
            _ => {}
        }
        let double = self.twice(h);
        self.grab(cx, h, x, y, double);
    }

    /// Whether this press on `h` is the second of two.
    pub fn twice(&mut self, h: Hit) -> bool {
        let now = Instant::now();
        let double = self.last_press.is_some_and(|(t, l)| l == h && now.duration_since(t) < DOUBLE);
        self.last_press = if double { None } else { Some((now, h)) };
        double
    }

    /// In the piano roll's page, where there is no step.
    fn beside_roll(&self, x: f32, y: f32) -> bool {
        self.page == Page::Editor && self.is_roll() && self.view_at(x, y) == Some(V::Detail) && inside(self.view(V::Detail).zone_rect(Zone::Main), x, y)
    }

    fn view_at(&self, x: f32, y: f32) -> Option<V> {
        VIEWS.into_iter().rev().find(|v| self.view(*v).is_shown() && inside(self.view(*v).area, x, y))
    }

    /// A press on `h`: a drag begins, or it acts.
    pub fn grab(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32, y: f32, double: bool) {
        let (ctrl, shift) = cx.modifiers();
        // A line is waiting: the knob pressed gets it, and does not turn.
        if let Hit::Knob(p) | Hit::Fader(p) = h {
            if self.connect.is_some() && Studio::is_project(p) && !matches!(p, P::Mod(..) | P::ModTo(..)) {
                return self.connect_knob(cx, p);
            }
        }
        match h {
            Hit::DjHold(track, key, v) => {
                self.set_dj(track, key, v as f32 / 1000.0);
                self.drag = Some(Drag::Hold { track, key });
                self.relayout(cx);
            }
            Hit::Piano => self.press_piano(cx, x, y),
            Hit::DjXy => {
                let Some(at) = VIEWS.iter().find_map(|v| self.view(*v).find(h).map(|i| self.view(*v).placed(i))) else { return };
                self.drag = Some(Drag::Xy { at });
                self.xy(cx, at, x, y);
            }
            Hit::Sound => {
                let Some(at) = self.view(V::Detail).find(h).map(|i| self.view(V::Detail).placed(i)) else { return };
                self.press_sound(cx, at, x, double);
            }
            Hit::Curve(slot) => {
                let Some(at) = VIEWS.iter().find_map(|v| self.view(*v).find(h).map(|i| self.view(*v).placed(i))) else { return };
                let near = |d: &(f32, f32)| (d.0 - x).hypot(d.1 - y);
                let dots = self.eq_dots(slot, at);
                let Some(band) = (0..dots.len()).min_by(|a, b| near(&dots[*a]).total_cmp(&near(&dots[*b]))).filter(|b| near(&dots[*b]) < 22.0) else { return };
                self.drag = Some(Drag::Curve { slot, band, at });
                if double {
                    let (f, g, q) = EQ_KEYS[band];
                    for p in [f, g, q].into_iter().filter(|k| !k.is_empty()).map(|k| slot.knob(k)) {
                        self.turned(cx, p, self.spec(p).rest);
                    }
                    self.drag = None;
                    self.settled(cx, slot.knob(f));
                }
                self.mark_hit(cx, h);
            }
            Hit::Bars(t, m) => {
                let Some(at) = self.view(V::Detail).find(h).map(|i| self.view(V::Detail).placed(i)) else { return };
                self.drag = Some(Drag::Bars { t, m, at });
                self.draw_bar(cx, (t, m), at, x, y);
            }
            Hit::NoteRow(on) => {
                let Some(at) = VIEWS.iter().find_map(|v| self.view(*v).find(h).map(|i| self.view(*v).placed(i))) else { return };
                let Some(how) = self.press_note_row(on, at, x, y) else { return };
                self.drag = Some(Drag::Row { on, how, at });
                self.draw_note_row(cx, on, at, how, x, y);
            }
            Hit::Knob(p) => {
                let spec = self.spec(p);
                if double {
                    self.turned(cx, p, spec.rest);
                    return self.settled(cx, p);
                }
                let mut dial = dial_of(&spec, self.value(p));
                dial.press(y);
                self.drag = Some(Drag::Knob { hit: h, dial, log: spec.log });
                self.mark_hit(cx, h);
            }
            Hit::Fader(p) => {
                let Some(at) = VIEWS.iter().find_map(|v| self.view(*v).find(h).map(|i| self.view(*v).placed(i))) else { return };
                let m = fader::meter_rect(at);
                if inside(m, x, y) {
                    let meter = VIEWS.iter().find_map(|v| self.view(*v).find(h)).and_then(|i| match i.kind {
                        Kind::Fader { meter, .. } => Some(meter),
                        _ => None,
                    });
                    if let Some(m) = meter {
                        self.press(cx, Hit::ClipLight(m), x, y);
                    }
                    return;
                }
                if double {
                    self.turned(cx, p, 1.0);
                    return self.settled(cx, p);
                }
                let from = (self.value(p) as f32, y);
                self.drag = Some(Drag::Fader { p, at, from });
                // A press beside the thumb brings it there.
                let t = fader::track(at);
                let thumb = t.1 + t.3 * (1.0 - fader::place(from.0));
                if (y - thumb).abs() > 7.0 && !shift {
                    self.turned(cx, p, fader::gain_at(at, y) as f64);
                }
            }
            Hit::Select(s) => {
                let Some(r) = self.hit_rect(h) else { return };
                self.open_select(cx, s, r);
            }
            Hit::Export => {
                // From the commands under More it opens where they were.
                let r = self.hit_rect(h).or(self.top.bar.more).unwrap_or_default();
                self.open_select(cx, S::Export, r);
            }
            Hit::Field(f) => {
                let once = !matches!(f, F::Track(_) | F::LaunchTrack(_));
                if f == F::Search {
                    self.search.focused = true;
                    let r = self.hit_rect(h).unwrap_or_default();
                    self.search.click(&self.text.borrow(), r, x, 13.5);
                    return self.mark(cx, r);
                }
                if let Some((e, field)) = self.editing.as_mut().filter(|(e, _)| *e == f) {
                    let _ = e;
                    let r = VIEWS.iter().find_map(|v| self.views[*v as usize].find(h).map(|i| self.views[*v as usize].placed(i))).or(self.bar_items.iter().find(|i| i.hit == Some(h)).map(|i| i.r)).unwrap_or_default();
                    field.click(&self.text.borrow(), r, x, 13.5);
                    return self.mark(cx, r);
                }
                if once || double {
                    let value = VIEWS.iter().find_map(|v| self.view(*v).find(h)).or(self.bar_items.iter().find(|i| i.hit == Some(h))).and_then(|i| match &i.kind {
                        Kind::Field { value, .. } => Some(value.clone()),
                        _ => None,
                    });
                    self.edit_field(cx, f, &value.unwrap_or_default());
                } else if let F::Track(n) = f {
                    // The first click is on the track itself.
                    self.press(cx, Hit::Head(n), x, y);
                }
            }
            Hit::More => {
                let pages = self.pages();
                let fill = self.fill(&pages);
                self.top.toggle_menu(&*self.text.borrow(), &fill, (self.w, self.h));
                cx.mark(self.win);
            }
            Hit::Clip(i) => {
                let (i, uid) = (i as usize, self.arr.clips[i as usize].uid);
                if shift && !self.cutting && !cx.alt() && !self.panes.is_stacked() {
                    return self.turn_clip(cx, uid);
                }
                self.select_clip(cx, Sel::Arr(i));
                // The scissors, or Alt: cut where the line shows.
                if self.cutting || cx.alt() {
                    let beat = self.cut_beat(x, y, shift);
                    self.set_cut(cx, None);
                    return self.split_at(cx, i, beat);
                }
                if double {
                    return self.open_clip(cx);
                }
                if self.picked_clips().len() > 1 {
                    let track = edit::track_of(&self.arr, &self.arr.clips[i]);
                    self.drag = Some(Drag::Clips { uid, start: (x, y), track, before: self.clips_were(), moved: false, copy: ctrl });
                    return;
                }
                self.drag = Some(Drag::Clip { i, start: (x, y), before: Box::new(self.arr.clips[i].clone()), moved: false, copy: ctrl });
            }
            Hit::ClipStart(i) => {
                self.select_clip(cx, Sel::Arr(i as usize));
                self.drag = Some(Drag::ClipStart { i: i as usize, x, before: Box::new(self.arr.clips[i as usize].clone()), moved: false });
            }
            Hit::ClipEnd(i) => {
                self.select_clip(cx, Sel::Arr(i as usize));
                let beats = self.clip_beats(&self.arr.clips[i as usize]);
                self.drag = Some(Drag::ClipEnd { i: i as usize, x, beats, moved: false });
            }
            Hit::Write(a) => {
                self.song_focus(cx, Some(a));
                let (lx, ly) = self.song_at(x, y);
                {
                    let text = self.text.borrow();
                    match a {
                        Area::Style => self.songs.style.press(lx, ly, shift, &*text),
                        Area::Lyrics => self.songs.lyrics.press(lx, ly, shift, &*text),
                    }
                }
                self.drag = Some(Drag::Write(a));
                self.mark_area_text(cx, a);
            }
            Hit::EndGrip => self.drag = Some(Drag::End { x, length: self.arr.length_beats }),
            Hit::Lane(t) => {
                if double {
                    let beat = self.arranger_at(x, y).0;
                    return self.add_clip_at(cx, t as usize, beat);
                }
                if self.panes.is_stacked() {
                    self.press(cx, h, x, y);
                    self.drag = Some(Drag::Pan { v: V::Arr, at: (x, y) });
                    return;
                }
                if !ctrl && !shift {
                    self.press(cx, h, x, y);
                }
                self.press_marquee(cx, V::Arr, (x, y), None);
            }
            Hit::AutoLane(t, l) => self.press_lane(cx, t as usize, l as usize, x, y, double),
            Hit::Cell(..) if double => {
                self.press(cx, h, x, y);
                self.open_clip(cx);
            }
            Hit::Steps => self.press_steps(cx, x, y),
            Hit::Keys => {
                let v = self.view(V::Detail);
                let pitch = self.roll().pitch_at(v.local(Zone::Left, x, y).1);
                self.key_down = Some(pitch);
                self.hold_key();
                self.hear(Some(pitch), 0);
                self.mark(cx, self.view(V::Detail).zone_rect(Zone::Left));
                self.set_readout(cx, self.readout.clone());
            }
            Hit::Roll => self.press_roll(cx, x, y, double),
            Hit::Graph(g) => {
                let Some(at) = VIEWS.iter().find_map(|v| self.view(*v).find(h).map(|i| self.view(*v).placed(i))) else { return };
                if let G::Module(i) = g {
                    self.maker.module = Some(i as usize);
                }
                let dots = self.curve_dots(g, at);
                let near = |d: &(f32, f32)| (d.0 - x).hypot(d.1 - y);
                let Some(dot) = (0..dots.len()).min_by(|a, b| near(&dots[*a]).total_cmp(&near(&dots[*b]))) else {
                    // A wave has no dots: a press goes to the next one.
                    if let Some(crate::maker::Shape::Wave { wave, .. }) = self.shape(g) {
                        self.press(cx, Hit::Turn(wave, true), x, y);
                    }
                    return;
                };
                if double {
                    if let Some(p) = self.curve_knob(g, dot as u8) {
                        self.turned(cx, p, self.spec(p).rest);
                        return self.settled(cx, p);
                    }
                }
                self.drag = Some(Drag::Graph { g, dot: dot as u8, at });
                self.mark_hit(cx, h);
            }
            Hit::Slide(p) => {
                let Some((at, up)) = VIEWS.iter().find_map(|v| self.view(*v).find(h).map(|i| (self.view(*v).placed(i), matches!(i.kind, Kind::Slide { up: true, .. })))) else { return };
                let s = self.spec(p);
                if double {
                    self.turned(cx, p, s.rest);
                    return self.settled(cx, p);
                }
                self.drag = Some(Drag::Slide { p, up, at });
                self.turned(cx, p, crate::curves::slide_at(at, up, x, y, s.min, s.max));
            }
            Hit::Source(s) => {
                self.drag = Some(Drag::Source(s, (x, y)));
                self.mark(cx, self.view(V::Build).area);
            }
            Hit::Map => {
                let Some(at) = self.view(V::Foot).find(h).map(|i| self.view(V::Foot).placed(i)) else { return };
                self.drag = Some(Drag::Map { at });
                self.go_on_map(cx, at, x, y);
            }
            Hit::MakerSounds => {
                let r = self.hit_rect(h).unwrap_or_default();
                self.open_select(cx, S::Sounds, r);
            }
            Hit::MacroMenu(m) => {
                let r = self.hit_rect(h).unwrap_or_default();
                self.open_select(cx, S::MacroKnobs(m), (r.0, r.1, r.2.max(170.0), r.3));
            }
            Hit::AddModule => {
                // In sight, a step away from the last one.
                let (v, z) = (self.view(V::Build), self.patch_zoom());
                let n = self.patch().map_or(0, |p| p.modules.len());
                self.maker.next = (((v.sx.offset() + 40.0 + (n % 4) as f32 * 30.0) / z, (v.sy.offset() + 40.0 + (n % 5) as f32 * 26.0) / z), None);
                let r = self.hit_rect(h).unwrap_or_default();
                self.open_select(cx, S::AddModule, (r.0, r.1, 170.0, r.3));
            }
            Hit::Module(i) => {
                let Some(at) = self.patch().and_then(|p| crate::maker::places(p).get(i as usize).copied()) else { return };
                if self.maker.module != Some(i as usize) {
                    self.maker.module = Some(i as usize);
                    self.mark(cx, self.view(V::Build).area);
                }
                self.drag = Some(Drag::Module { i: i as usize, start: (x, y), at, moved: false });
            }
            Hit::Port(m, p, input) => {
                if double {
                    return self.unplug(cx, m as usize, p as usize, input);
                }
                let to = self.view(V::Build).local(Zone::Main, x, y);
                self.drag = Some(Drag::Cable { module: m as usize, port: p as usize, input, to });
            }
            Hit::Canvas if double => {
                self.maker.next = (self.on_patch(x, y), None);
                self.open_select(cx, S::AddModule, (x, y, 170.0, 2.0));
            }
            Hit::Canvas => {
                if self.maker.module.take().is_some() {
                    self.mark(cx, self.view(V::Build).area);
                }
                self.drag = Some(Drag::Pan { v: V::Build, at: (x, y) });
            }
            h => self.press(cx, h, x, y),
        }
    }

    /// The list of a track's R, under it.
    pub fn open_arm(&mut self, cx: &mut Cx<Self>, t: usize) {
        let v = self.view(V::Arr);
        let r = v.items.iter().find(|i| i.hit == Some(Hit::Arm(t as u8))).and_then(|i| v.on_screen(i));
        self.open_select(cx, S::Arm(t as u8), r.unwrap_or((14.0, self.h - 60.0, 20.0, 20.0)));
    }

    fn open_select(&mut self, cx: &mut Cx<Self>, s: S, r: (f32, f32, f32, f32)) {
        let items = self.options(s);
        if items.is_empty() {
            return;
        }
        let m = Menu::open(&*self.text.borrow(), &items, self.chosen(s), r, (self.w, self.h));
        self.select = Some((s, m));
        cx.mark(self.win);
    }

    fn chose(&mut self, cx: &mut Cx<Self>, s: S, i: usize) {
        let owner = match s {
            S::AddTrackFx(t) => Some(Owner::Track(t)),
            S::AddMasterFx => Some(Owner::Master),
            _ => None,
        };
        if let Some(o) = owner.filter(|_| i >= lite_studio_core::fx::EFFECT_KINDS.len()) {
            self.open_browser(cx, Tab::Effects, Browse::Insert(o));
            // To the plug-ins, after the effects of Studio.
            self.layout();
            self.views[V::Browser as usize].sy.jump(i as f32 * crate::views::ROW_H);
            return cx.mark(self.win);
        }
        match s {
            S::Maker => return self.choose_maker(cx, i),
            S::Sounds => return self.take_maker_sound(cx, i),
            _ => {}
        }
        let did = self.choose(s, i);
        if s == S::Export {
            return self.export(cx);
        }
        self.note = None;
        // A longer pattern does not grow over the next clip.
        if let (true, S::Steps, Sel::Arr(c)) = (did, s, self.sel) {
            if let Some(room) = edit::room_after(&self.arr, c, &self.lens).filter(|r| *r < self.clip_beats(&self.arr.clips[c])) {
                self.arr.clips[c].length_beats = Some(room);
            }
        }
        if did && Studio::is_project_choice(s) {
            self.changed(cx);
        } else {
            self.relayout(cx);
        }
        if s == S::Kind && self.page == Page::Editor && self.is_roll() {
            self.show_notes();
        }
        if s == S::Kind {
            self.need_sound(cx);
        }
        // A space of its own, and no file yet.
        if let S::Named(p) = s {
            if let Some((slot, "space")) = Slot::of(p) {
                if self.effect(slot).is_some_and(|e| crate::params::plays_file(e) && e.file.is_none()) {
                    self.open_browser(cx, Tab::Audio, Browse::Space(slot));
                }
            }
        }
    }

    /// A knob turned to `v`: heard at once, only its own place repainted.
    pub fn turned(&mut self, cx: &mut Cx<Self>, p: P, v: f64) {
        self.set_value(p, v);
        if matches!(p, P::LaunchLevel(_) | P::LaunchPan(_)) {
            self.player.sync_launcher(&self.lch.set_for(&self.scenes));
        } else if Studio::is_project(p) {
            // The rhythm of a voice, or a file at another tempo, is made when
            // it settles.
            let made = Slot::of(p).is_some_and(|(s, k)| self.effect(s).is_some_and(|e| lite_studio_core::fx::is_built(&e.kind, k)));
            if !made && !matches!(p, P::VOctave | P::VDegree | P::VAccent | P::ClipTempo | P::ClipPitch) {
                self.edited();
            }
        }
        let said = self.say_value(p);
        self.set_readout(cx, said);
        let h = if VIEWS.iter().any(|v| self.view(*v).find(Hit::Fader(p)).is_some()) { Hit::Fader(p) } else { Hit::Knob(p) };
        self.mark_hit(cx, h);
        if matches!(p, P::Synth("start" | "end" | "sense" | "parts")) {
            self.mark_hit(cx, Hit::Sound);
        }
        if let Some((slot, _)) = Slot::of(p) {
            self.mark_hit(cx, Hit::Curve(slot));
        }
        // A macro turns other knobs; a level shows in two places.
        if matches!(p, P::Macro(_)) {
            self.mark(cx, self.view(V::Detail).area);
        }
        if self.is_maker() {
            self.mark_made(cx, p);
        }
        if matches!(p, P::ClipGain | P::ClipOffset | P::ClipTempo | P::FadeIn | P::FadeOut) {
            self.mark(cx, self.view(V::Arr).area);
            self.mark(cx, self.view(V::Detail).area);
        }
    }

    /// The knob was let go.
    fn settled(&mut self, cx: &mut Cx<Self>, p: P) {
        if matches!(p, P::Dj(..) | P::KeysForce) {
            return;
        }
        if self.is_maker() {
            self.relayout(cx);
        }
        match p {
            P::VOctave | P::VDegree | P::VAccent => {
                self.changed(cx);
                if p != P::VAccent {
                    self.hear(None, self.pad);
                }
            }
            P::ClipTempo | P::ClipPitch => self.refit(cx),
            // The space is made anew at its length.
            P::TrackFx(_, _, "length") | P::MasterFx(_, "length") | P::VFx(_, "length") | P::PadFx(_, "length") => self.changed(cx),
            P::ClipGain | P::ClipOffset | P::FadeIn | P::FadeOut => self.relayout(cx),
            // Nothing playing: the new sound is heard on its own.
            P::Synth(_) | P::VFx(..) | P::Pad(_) | P::PadLevel | P::PadPan | P::PadFx(..) | P::Macro(_) | P::Patch(..) if !self.is_sounding() && self.previewing == crate::Preview::None => self.hear(None, self.pad),
            _ => {}
        }
    }

    /* ── lanes, steps, notes ── */

    fn press_lane(&mut self, cx: &mut Cx<Self>, t: usize, l: usize, x: f32, y: f32, double: bool) {
        let v = self.view(V::Arr);
        let (lx, ly) = v.local(Zone::Main, x, y);
        let top = self.auto_y(t, l);
        let Some(tr) = self.arr.tracks.get(t) else { return };
        let path = tr.automation.lanes.get(l).map_or("track.level".to_string(), |l| l.param.clone());
        let (min, max) = self.lane_range(t, &path);
        let h = crate::views::AUTO_H - 10.0;
        let near = tr.automation.lanes.get(l).and_then(|l| {
            l.points.iter().position(|p| {
                let py = top + 5.0 + h * (1.0 - ((p.value - min) / (max - min).max(1e-9)) as f32);
                (self.scale.x(p.beat) - lx).abs() < 8.0 && (py - ly).abs() < 9.0
            })
        });
        let scale = self.scale;
        let lane = edit::lane_for(&mut self.arr.tracks[t], &path);
        match near {
            Some(i) if double => {
                lane.points.remove(i);
                self.changed(cx);
            }
            Some(point) => self.drag = Some(Drag::Point { track: t, lane: l, point }),
            None => {
                let beat = (scale.beat(lx) * 4.0).round().max(0.0) / 4.0;
                let value = lane_value(ly - top, h, min, max);
                let at = lane.points.partition_point(|p| p.beat <= beat);
                lane.points.insert(at, AutomationPoint { beat, value });
                self.last_press = None;
                self.drag = Some(Drag::Point { track: t, lane: l, point: at });
                self.relayout_view(cx, V::Arr);
            }
        }
    }

    fn press_steps(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        let (lx, ly) = self.view(V::Detail).local(Zone::Main, x, y);
        let Some(cell) = self.grid().at(lx, ly) else { return };
        let on = self.set_step(cell, None);
        self.drag = Some(Drag::Steps { on, last: cell });
        self.voice = cell.0;
        if on {
            self.hear(None, 0);
        }
        self.relayout_view(cx, V::Detail);
    }

    /// Sets a step (`None`: the other way round). Whether it is on now.
    fn set_step(&mut self, (row, step): (usize, usize), want: Option<bool>) -> bool {
        let (unit, steps) = (self.unit(), self.pattern().map_or(16, |p| p.steps));
        let mut on = false;
        self.with_pattern(|p| {
            if let Some(v) = p.voices.get_mut(row) {
                on = edit::set_cell(v, step as f64 * unit, unit, steps, want);
            }
        });
        on
    }

    fn press_roll(&mut self, cx: &mut Cx<Self>, x: f32, y: f32, double: bool) {
        let (lx, ly) = self.view(V::Detail).local(Zone::Main, x, y);
        let steps = self.pattern().map_or(16, |p| p.steps);
        // Notes written out from a rhythm become the voice's own.
        self.with_voice(|v| edit::own_notes(v, steps));
        let at = self.cell_at(lx);
        match self.roll_at(&self.roll_notes(), lx, ly) {
            Some(pianoroll::Hit::Note(i) | pianoroll::Hit::End(i)) if double => {
                self.note = Some(i);
                self.picks.notes.clear();
                self.delete_picked_notes(cx);
            }
            Some(h @ (pianoroll::Hit::Note(i) | pianoroll::Hit::End(i))) => {
                let Some(n) = self.voice().and_then(|v| v.notes.get(i)).cloned() else { return };
                let (ctrl, shift) = cx.modifiers();
                if shift && !self.panes.is_stacked() {
                    return self.turn_note(cx, i);
                }
                if let Some(row) = self.voice().map(|v| self.pitch_of(v, &n)) {
                    self.hear_row(row);
                }
                if self.is_hits() {
                    self.pad = n.degree.rem_euclid(16) as usize;
                }
                // In the group it takes the group along.
                if !self.picked_notes().contains(&i) {
                    self.picks.notes.clear();
                }
                self.note = Some(i);
                self.mark(cx, self.view(V::Detail).area);
                let before = self.notes_were();
                self.drag = Some(Drag::Notes { i, start: (x, y), before, stretch: matches!(h, pianoroll::Hit::End(_)), copy: ctrl, moved: false, new: false });
            }
            // With Alt, and by finger, the note is drawn at once.
            Some(pianoroll::Hit::Empty { pitch, .. }) if !self.panes.is_stacked() && !cx.alt() => self.press_marquee(cx, V::Detail, (x, y), Some((at, pitch))),
            Some(pianoroll::Hit::Empty { pitch, .. }) => {
                let i = self.new_note(at, pitch);
                // Drawn on: a drag from here stretches the new note.
                self.drag = Some(Drag::Notes { i, start: (x, y), before: self.notes_were(), stretch: true, copy: false, moved: false, new: true });
                self.relayout_view(cx, V::Detail);
            }
            None => {}
        }
    }

    /// The selected notes as they are, for a drag.
    fn notes_were(&self) -> Vec<(usize, NoteOverride)> {
        let Some(v) = self.voice() else { return Vec::new() };
        self.picked_notes().into_iter().map(|i| (i, v.notes[i].clone())).collect()
    }

    /// One cell long, from `at` steps on.
    fn new_note(&mut self, at: f64, row: i32) -> usize {
        let (os, unit) = (self.octave_steps(), self.unit());
        let Some(v) = self.voice() else { return 0 };
        let (degree, octave) = match v.kind.as_str() {
            "drumkit" => (15 - row, 0),
            _ if edit::is_one_drum(v) => (v.degree, v.octave),
            _ => (row - os * v.octave, v.octave),
        };
        if v.kind == "drumkit" {
            self.pad = degree.clamp(0, 15) as usize;
        }
        let n = NoteOverride { degree, octave, ..NoteOverride::default() }.placed(at, unit);
        self.with_voice(|v| v.notes.push(n));
        let i = self.voice().map_or(0, |v| v.notes.len().saturating_sub(1));
        self.hear_row(row);
        self.picks.notes.clear();
        self.note = Some(i);
        self.last_press = None;
        i
    }

    /// A click on empty ground.
    pub fn write_note(&mut self, cx: &mut Cx<Self>, at: f64, row: i32) {
        let steps = self.pattern().map_or(16, |p| p.steps);
        self.with_voice(|v| edit::own_notes(v, steps));
        self.new_note(at, row);
        self.with_voice(|v| edit::rhythm_from_notes(v, steps));
        self.changed(cx);
    }

    /* ── the cut ── */

    /// The beat a cut at the pointer takes: on the grid unless Shift.
    fn cut_beat(&self, x: f32, y: f32, free: bool) -> f64 {
        let beat = self.arranger_at(x, y).0;
        let grid = self.scale.snap();
        if free {
            beat
        } else {
            (beat / grid).round() * grid
        }
    }

    /// The line that shows where a cut would fall follows the pointer.
    fn aim_cut(&mut self, cx: &mut Cx<Self>, h: Option<Hit>, x: f32, y: f32) {
        let (_, shift) = cx.modifiers();
        let at = match h {
            Some(Hit::Clip(i) | Hit::ClipStart(i) | Hit::ClipEnd(i)) if self.cutting || cx.alt() => Some((i as usize, self.cut_beat(x, y, shift))),
            _ => None,
        };
        self.set_cut(cx, at);
    }

    /// Moves the line: only the strips it leaves and takes are painted.
    pub fn set_cut(&mut self, cx: &mut Cx<Self>, at: Option<(usize, f64)>) {
        if at == self.cut_at {
            return;
        }
        for (i, beat) in [self.cut_at, at].into_iter().flatten() {
            let v = self.view(V::Arr);
            let Some(c) = v.find(Hit::Clip(i as u16)).and_then(|item| v.on_screen(item)) else { continue };
            let x = v.origin(Zone::Main).0 + self.scale.x(beat);
            self.mark(cx, (x - 4.0, c.1, 64.0, c.3));
        }
        self.cut_at = at;
    }

    /// The two-way pad: across is the filter, up is the echo.
    fn xy(&mut self, cx: &mut Cx<Self>, at: lite_ui::R, x: f32, y: f32) {
        let t = self.dj_track;
        let across = ((x - at.0) / at.2.max(1.0) * 2.0 - 1.0).clamp(-1.0, 1.0);
        let up = (1.0 - (y - at.1) / at.3.max(1.0)).clamp(0.0, 1.0);
        self.set_dj(t, lite_studio_core::dj::Key::Filter, if across.abs() < 0.06 { 0.0 } else { across });
        self.set_dj(t, lite_studio_core::dj::Key::Echo, if up < 0.06 { 0.0 } else { up });
        self.mark(cx, self.view(V::Detail).area);
    }

    /// The step under the pointer takes its height.
    fn draw_bar(&mut self, cx: &mut Cx<Self>, (t, m): (u8, u8), at: lite_ui::R, x: f32, y: f32) {
        let Some(steps) = self.arr.tracks.get_mut(t as usize).and_then(|t| t.mods.get_mut(m as usize)).map(|m| &mut m.steps).filter(|s| !s.is_empty()) else { return };
        let i = ((x - at.0) / at.2 * steps.len() as f32).clamp(0.0, steps.len() as f32 - 1.0) as usize;
        steps[i] = ((1.0 - ((y - at.1) / at.3).clamp(0.0, 1.0)) as f64 * 100.0).round() / 100.0;
        self.mark_hit(cx, Hit::Bars(t, m));
    }

    /* ── the sound of a sampler ── */

    /// On a cut: it moves, or twice, goes. Elsewhere: the slice is heard, or
    /// twice, cut in two there.
    fn press_sound(&mut self, cx: &mut Cx<Self>, at: lite_ui::R, x: f32, double: bool) {
        let Some(info) = self.sound_info() else { return self.press(cx, Hit::PickSound, x, 0.0) };
        let here = ((x - at.0) / at.2).clamp(0.0, 1.0) as f64 * info.duration;
        let near = 6.0 * info.duration / at.2 as f64;
        let Some(cuts) = self.sound_cuts() else { return self.hear(None, 0) };
        // The first is where the part begins: its knob moves it.
        let on = (1..cuts.len()).filter(|i| (cuts[*i] - here).abs() < near).min_by(|a, b| (cuts[*a] - here).abs().total_cmp(&(cuts[*b] - here).abs()));
        match on {
            Some(n) if double => {
                self.cut_by_hand(cuts.iter().enumerate().skip(1).filter(|(i, _)| *i != n).map(|c| *c.1).collect());
                self.changed(cx);
            }
            Some(n) => self.drag = Some(Drag::Slice { n, at }),
            None if double && cuts.len() < sample::MAX_SLICES => {
                let mut all: Vec<f64> = cuts[1..].to_vec();
                all.push(here);
                self.cut_by_hand(all);
                self.changed(cx);
            }
            None => {
                let Some(n) = cuts.iter().rposition(|c| *c <= here) else { return };
                let root = self.voice().map_or(57.0, |v| edit::knob_value(v, "root"));
                let semis = root + n as f64 - 69.0;
                self.hear(Some((semis * self.octave_steps() as f64 / 12.0).round() as i32), 0);
            }
        }
    }

    /// The cuts after the first are these, whatever found them before.
    fn cut_by_hand(&mut self, mut cuts: Vec<f64>) {
        cuts.sort_by(f64::total_cmp);
        self.with_voice(|v| {
            if let Some(s) = &mut v.sample {
                s.cuts = cuts;
            }
            edit::set_knob(v, "slice", sample::BY_HAND);
        });
    }

    fn move_cut(&mut self, cx: &mut Cx<Self>, n: usize, at: lite_ui::R, x: f32) {
        let (Some(cuts), Some(info)) = (self.sound_cuts(), self.sound_info()) else { return };
        if n >= cuts.len() {
            return;
        }
        let end = self.voice().map_or(1.0, |v| edit::knob_value(v, "end")) * info.duration;
        // Never past its neighbours.
        let (lo, hi) = (cuts[n - 1] + 0.031, cuts.get(n + 1).copied().unwrap_or(end) - 0.031);
        if lo >= hi {
            return;
        }
        let mut all = cuts[1..].to_vec();
        all[n - 1] = (((x - at.0) / at.2) as f64 * info.duration).clamp(lo, hi);
        self.cut_by_hand(all);
        self.mark_hit(cx, Hit::Sound);
    }

    /// An audio clip becomes slices on a sampler.
    fn slice_clip(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(info) = self.arr.clips.get(i).and_then(|c| c.audio.as_ref()).and_then(|a| self.infos.get(&a.src)).and_then(|i| i.as_ref().ok()) else { return };
        let (duration, attacks) = (info.duration, info.attacks.clone());
        if let Some(first) = edit::slice(&mut self.arr, i, duration, &attacks, &self.lens) {
            self.changed(cx);
            self.select_clip(cx, Sel::Arr(first));
            self.show_page(cx, Page::Devices);
        }
    }

    /* ── drag ── */

    fn dragged(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        if matches!(self.drag, Some(Drag::Play)) {
            return self.slide_piano(cx, x, y);
        }
        let (_, shift) = cx.modifiers();
        let Some(mut d) = self.drag.take() else { return };
        let quarter = |v: f64| (v * 4.0).round() / 4.0;
        let snap = |v: f64| if shift { quarter(v) } else { v.round() };
        match &mut d {
            Drag::Hold { .. } => {}
            Drag::Xy { at } => self.xy(cx, *at, x, y),
            Drag::Bars { t, m, at } => self.draw_bar(cx, (*t, *m), *at, x, y),
            Drag::Row { on, how, at } => self.draw_note_row(cx, *on, *at, *how, x, y),
            Drag::Play => {}
            Drag::Slice { n, at } => self.move_cut(cx, *n, *at, x),
            Drag::Curve { slot, band, at } => {
                let (f, g, _) = EQ_KEYS[*band];
                let hz = lite_studio_core::scope::hz_at(((x - at.0) / at.2).clamp(0.0, 1.0) as f64);
                let db = (0.5 - (y - at.1) / at.3) as f64 * 54.0;
                for (k, v) in [(f, hz), (g, (db * 2.0).round() / 2.0)] {
                    if !k.is_empty() {
                        let p = slot.knob(k);
                        let s = self.spec(p);
                        self.turned(cx, p, v.clamp(s.min, s.max));
                    }
                }
            }
            Drag::Knob { hit, dial, log } => {
                if let Hit::Knob(p) = *hit {
                    if dial.drag(y, shift) {
                        let v = undial(dial, *log);
                        self.turned(cx, p, v);
                    }
                }
            }
            Drag::Fader { p, at, from } => {
                let g = if shift { fader::gain_fine(from.0, y - from.1) } else { fader::gain_at(*at, y) };
                if !shift {
                    *from = (g, y);
                }
                self.turned(cx, *p, g as f64);
            }
            Drag::Clip { i, start, before, moved, copy } => {
                if !*moved && (x - start.0).hypot(y - start.1) >= SLOP {
                    *moved = true;
                    if *copy {
                        // The original stays; a copy goes with the pointer.
                        let mut c = (**before).clone();
                        c.uid = 0;
                        self.arr.clips.push(c);
                        *i = self.arr.clips.len() - 1;
                        self.sel = Sel::Arr(*i);
                    }
                }
                if *moved {
                    let ly = self.view(V::Arr).local(Zone::Main, x, y).1;
                    let to = self.track_at(ly).and_then(|t| self.arr.tracks.get(t)).filter(|t| t.kind != BUS).map(|t| t.id.clone());
                    let start = snap(before.start + self.scale.beat(x - start.0)).max(0.0);
                    if let Some(c) = self.arr.clips.get_mut(*i) {
                        if c.start != start || to.as_ref().is_some_and(|t| *t != c.track) {
                            c.start = start;
                            c.track = to.unwrap_or(c.track.clone());
                            self.relayout_view(cx, V::Arr);
                        }
                    }
                }
            }
            Drag::Clips { uid, start, track, before, moved, copy } => {
                if !*moved && (x - start.0).hypot(y - start.1) >= SLOP {
                    *moved = true;
                    if *copy {
                        // The originals stay; copies go with the pointer.
                        self.double_clips();
                        *uid = 0;
                        *before = self.clips_were();
                    }
                }
                if *moved {
                    let ly = self.view(V::Arr).local(Zone::Main, x, y).1;
                    let tracks = match (self.track_at(ly), &track) {
                        (Some(to), Some(from)) => to as i32 - *from as i32,
                        _ => 0,
                    };
                    let first = before.iter().map(|b| b.1).fold(f64::INFINITY, f64::min);
                    let beats = snap(first + self.scale.beat(x - start.0)) - first;
                    pick::move_clips(&mut self.arr, before, beats, tracks);
                    self.relayout_view(cx, V::Arr);
                }
            }
            Drag::Marquee(d) => self.draw_marquee(cx, d, x, y),
            Drag::ClipStart { i, x: x0, before, moved } => {
                let delta = snap(self.scale.beat(x - *x0));
                let bpm = self.arr.bpm;
                if let Some(c) = self.arr.clips.get_mut(*i) {
                    edit::trim_start(c, before, delta, bpm, &self.lens);
                    *moved |= c.start != before.start;
                }
                self.relayout_view(cx, V::Arr);
            }
            Drag::ClipEnd { i, x: x0, beats, moved } => {
                let bpm = self.arr.bpm;
                if let Some(c) = self.arr.clips.get_mut(*i) {
                    let to = snap(*beats + self.scale.beat(x - *x0)).max(0.25).min(edit::longest(c, bpm, &self.lens));
                    if (to - edit::clip_beats(c, bpm, &self.lens)).abs() > 1e-9 {
                        c.length_beats = Some(to);
                        *moved = true;
                        self.relayout_view(cx, V::Arr);
                    }
                }
            }
            Drag::End { x: x0, length } => {
                let q = self.scale.snap();
                let to = ((*length + self.scale.beat(x - *x0)) / q).round() * q;
                self.arr.length_beats = to.clamp(4.0, lite_studio_core::engine::MAX_BEATS);
                self.relayout_view(cx, V::Arr);
            }
            Drag::Point { track, lane, point } => {
                let top = self.auto_y(*track, *lane as usize);
                let (lx, ly) = self.view(V::Arr).local(Zone::Main, x, y);
                let path = self.arr.tracks.get(*track).and_then(|t| t.automation.lanes.get(*lane)).map(|l| l.param.clone()).unwrap_or_default();
                let (min, max) = self.lane_range(*track, &path);
                let beat = quarter(self.scale.beat(lx)).max(0.0);
                if let Some(l) = self.arr.tracks.get_mut(*track).and_then(|t| t.automation.lanes.get_mut(*lane)) {
                    if let Some(p) = l.points.get_mut(*point) {
                        *p = AutomationPoint { beat, value: lane_value(ly - top, crate::views::AUTO_H - 10.0, min, max) };
                        // Points stay in time order; the one held keeps hold.
                        while *point > 0 && l.points[*point - 1].beat > beat {
                            l.points.swap(*point, *point - 1);
                            *point -= 1;
                        }
                        while *point + 1 < l.points.len() && l.points[*point + 1].beat < beat {
                            l.points.swap(*point, *point + 1);
                            *point += 1;
                        }
                    }
                }
                self.mark(cx, self.view(V::Arr).area);
            }
            Drag::Notes { i, start, before, stretch, copy, moved, .. } => {
                let r = self.roll();
                let unit = self.unit();
                let by = (((x - start.0) as f64 / r.cell.0 as f64 / unit).round() * unit, -((y - start.1) / r.cell.1).round() as i32);
                if by != (0.0, 0) && !*moved {
                    *moved = true;
                    if *copy && !*stretch {
                        // The originals stay; copies go with the pointer.
                        let from = self.voice().map_or(0, |v| v.notes.len());
                        *i = from + before.iter().position(|b| b.0 == *i).unwrap_or(0);
                        for (n, b) in before.iter_mut().enumerate() {
                            b.0 = from + n;
                        }
                        self.with_voice(|v| v.notes.extend(before.iter().map(|b| b.1.clone())));
                        (self.note, self.picks.notes) = (Some(*i), before.iter().map(|b| b.0).collect());
                    }
                }
                let (os, steps) = (self.octave_steps(), r.steps as u32);
                let pitch = |s: &Self| s.voice().and_then(|v| Some(s.pitch_of(v, v.notes.get(*i)?)));
                let was = (pitch(self), self.voice().map(|v| v.notes.clone()));
                self.with_voice(|v| if *stretch { pick::stretch_notes(v, before, by.0, unit, steps) } else { pick::move_notes(v, before, by, steps, os) });
                let now = pitch(self);
                if let Some(row) = now.filter(|_| now != was.0) {
                    self.hear_row(row);
                }
                if self.voice().map(|v| &v.notes) != was.1.as_ref() {
                    self.relayout_view(cx, V::Detail);
                }
            }
            Drag::Steps { on, last } => {
                let (lx, ly) = self.view(V::Detail).local(Zone::Main, x, y);
                if let Some(cell) = self.grid().at(lx, ly).filter(|c| c != last) {
                    *last = cell;
                    self.set_step(cell, Some(*on));
                    self.mark(cx, self.view(V::Detail).area);
                }
            }
            Drag::Module { i, start, at, moved } => {
                if !*moved && (x - start.0).hypot(y - start.1) < SLOP {
                    self.drag = Some(d);
                    return;
                }
                *moved = true;
                let z = self.patch_zoom();
                self.move_module(*i, (at.0 + (x - start.0) / z, at.1 + (y - start.1) / z));
                self.relayout_view(cx, V::Build);
            }
            Drag::Graph { g, dot, at } => self.drag_curve(cx, *g, *dot, *at, x, y),
            Drag::Slide { p, up, at } => {
                let s = self.spec(*p);
                self.turned(cx, *p, crate::curves::slide_at(*at, *up, x, y, s.min, s.max));
            }
            Drag::Source(_, to) => {
                *to = (x, y);
                self.mark(cx, self.view(V::Build).area);
            }
            Drag::Map { at } => self.go_on_map(cx, *at, x, y),
            Drag::Cable { to, .. } => {
                *to = self.view(V::Build).local(Zone::Main, x, y);
                self.mark(cx, self.view(V::Build).area);
            }
            Drag::Write(a) => {
                let (lx, ly) = self.song_at(x, y);
                {
                    let text = self.text.borrow();
                    match a {
                        Area::Style => self.songs.style.drag(lx, ly, &*text),
                        Area::Lyrics => self.songs.lyrics.drag(lx, ly, &*text),
                    };
                }
                self.mark_area_text(cx, *a);
            }
            Drag::Pan { v, at } => {
                let view = &mut self.views[*v as usize];
                let (dx, dy) = (at.0 - x, at.1 - y);
                let (ox, oy) = (view.sx.offset(), view.sy.offset());
                view.sx.jump(ox + dx);
                view.sy.jump(oy + dy);
                if (view.sx.offset(), view.sy.offset()) != (ox, oy) {
                    let a = view.area;
                    self.mark(cx, a);
                }
                *at = (x, y);
            }
        }
        self.drag = Some(d);
    }

    fn released(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        let Some(d) = self.drag.take() else { return };
        self.fresh();
        match d {
            // Not a change of the project: there is nothing to take back.
            Drag::Play => return self.leave_piano(cx),
            Drag::Knob { hit: Hit::Knob(p), dial, log } => {
                let _ = (dial, log);
                self.settled(cx, p);
                self.mark_hit(cx, Hit::Knob(p));
            }
            Drag::Knob { .. } | Drag::Pan { .. } | Drag::Xy { .. } | Drag::Map { .. } => {}
            Drag::Hold { track, key } => {
                self.set_dj(track, key, 0.0);
                self.relayout(cx);
            }
            Drag::Write(a) => self.songs.area(a).release(),
            Drag::Fader { p, .. } => self.settled(cx, p),
            Drag::Clip { i, moved, copy, .. } => {
                if moved {
                    self.sel = Sel::Arr(edit::make_room(&mut self.arr, i, &self.lens));
                    edit::fit_length(&mut self.arr, &self.lens);
                    self.changed(cx);
                } else if copy {
                    // The only one there was: Ctrl lets it go.
                    self.select_clip(cx, Sel::None);
                } else if self.panes.is_stacked() {
                    // No double click on a small screen: a tap opens.
                    self.open_clip(cx);
                }
            }
            Drag::ClipStart { i, moved, .. } | Drag::ClipEnd { i, moved, .. } => {
                if moved {
                    self.sel = Sel::Arr(edit::make_room(&mut self.arr, i, &self.lens));
                    edit::fit_length(&mut self.arr, &self.lens);
                    self.changed(cx);
                }
            }
            Drag::End { length, .. } => {
                if self.arr.length_beats != length {
                    self.changed(cx);
                }
            }
            Drag::Curve { slot, band, .. } => {
                self.mark_hit(cx, Hit::Curve(slot));
                self.settled(cx, slot.knob(EQ_KEYS[band].0));
            }
            Drag::Row { .. } => self.changed(cx),
            Drag::Point { .. } | Drag::Steps { .. } | Drag::Bars { .. } | Drag::Slice { .. } => self.changed(cx),
            Drag::Notes { i, before, copy, moved, new, .. } => {
                let steps = self.pattern().map_or(16, |p| p.steps);
                if !moved && !new {
                    // Only a click: with Ctrl in or out of the group, else this one alone.
                    if copy {
                        self.turn_note(cx, i);
                    } else {
                        self.pick_notes(cx, vec![i]);
                    }
                }
                let changed = new || self.voice().is_some_and(|v| before.iter().any(|(i, b)| v.notes.get(*i) != Some(b)) || v.rhythm != rhythm_now(v, steps));
                if changed {
                    self.with_voice(|v| edit::rhythm_from_notes(v, steps));
                    self.changed(cx);
                }
            }
            Drag::Marquee(d) => self.drop_marquee(cx, *d),
            Drag::Clips { uid, moved, copy, .. } => {
                if moved {
                    self.settle_group(cx);
                } else if copy {
                    self.turn_clip(cx, uid);
                } else {
                    self.pick_clips(cx, vec![uid]);
                }
            }
            Drag::Module { moved, .. } => {
                if moved {
                    self.changed(cx);
                }
            }
            Drag::Graph { g, dot, .. } => {
                if let Some(p) = self.curve_knob(g, dot) {
                    self.settled(cx, p);
                }
            }
            Drag::Slide { p, .. } => self.settled(cx, p),
            Drag::Source(s, _) => {
                self.mark(cx, self.view(V::Build).area);
                let onto = match self.hit_at(x, y) {
                    Some(Hit::Knob(p) | Hit::Slide(p)) => Some(p),
                    Some(Hit::Graph(G::Filter)) => Some(P::Synth("cutoff")),
                    _ => None,
                };
                if let Some(p) = onto {
                    self.route(cx, s, p);
                }
            }
            Drag::Cable { module, port, input, .. } => {
                let (m, p) = (module, port);
                let did = match self.hit_at(x, y) {
                    Some(Hit::Port(m2, p2, i2)) => self.plug(m, p, input, m2 as usize, p2 as usize, i2),
                    Some(Hit::Module(to) | Hit::Graph(G::Module(to))) => self.join(m, p, input, to as usize),
                    Some(Hit::Canvas) => {
                        // Nothing there yet: what it can be joined to.
                        self.maker.next = (self.on_patch(x, y), Some((m, p, input)));
                        self.open_select(cx, S::AddModule, (x, y, 170.0, 2.0));
                        false
                    }
                    _ => false,
                };
                if did {
                    self.changed(cx);
                }
                self.mark(cx, self.view(V::Build).area);
            }
        }
        // Whatever the drag did is one step to take back.
        self.remember();
    }

    /// What shows a knob elsewhere on the page than on itself.
    fn mark_made(&mut self, cx: &mut Cx<Self>, p: P) {
        let v = self.view(V::Build);
        // A way, a macro: the knob it moves is another one.
        let wide = matches!(p, P::Macro(_) | P::ModTo(..) | P::Synth("lfo_depth" | "lfo_amp" | "lfo_pan" | "fenv" | "vel_amp" | "vel_filter" | "pw"));
        for i in &v.items {
            let on = match i.kind {
                Kind::Graph(g) => wide || self.shape(g).is_some_and(|s| s.has(p)),
                Kind::Slide { p: q, .. } | Kind::Knob { p: q, .. } => wide || q == p,
                _ => false,
            };
            if let Some(r) = v.on_screen(i).filter(|_| on) {
                self.mark(cx, inflate(r, 3.0));
            }
        }
        self.relayout_view(cx, V::Head);
    }

    /* ── the right button ── */

    fn context(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        self.close_popups(cx);
        self.commit_field(cx);
        self.fresh();
        let it = |id, key: &'static str, icon| Entry::Item(MenuItem::new(id, t(key), icon));
        let bad = |id, key: &'static str| Entry::Item(MenuItem { danger: true, ..MenuItem::new(id, t(key), "ui/trash") });
        let copy = |all: bool| it(COPY, if all { "lite.studio.notes.copy" } else { "plugin.browser.pageMenu.copy" }, "ui/copy");
        let own = |on: bool| if on { it(TRACK_SOUND, "lite.studio.own.back", "ui/link") } else { it(OWN_SOUND, "lite.studio.own.only", crate::views::OWN) };
        let sounding = self.is_sounding();
        let mut e = vec![it(PLAY, if sounding { "plugin.studio.ctx.stop" } else { "plugin.studio.ctx.play" }, if sounding { "ui/stop" } else { "ui/play" }), Entry::Separator];
        self.menu_at = (0.0, 0);
        let hit = self.hit_at(x, y).or(self.beside_roll(x, y).then_some(Hit::Roll));
        'what: {
            match hit {
            Some(Hit::Clip(i) | Hit::ClipStart(i) | Hit::ClipEnd(i)) => {
                self.select_clip(cx, Sel::Arr(i as usize));
                self.in_editor = false;
                if self.picked_clips().len() > 1 {
                    e.push(copy(false));
                    e.push(it(CUT, "plugin.browser.pageMenu.cut", "ui/scissors"));
                    e.push(it(DUPLICATE, "plugin.studio.project.duplicate", "ui/copy"));
                    e.push(bad(DELETE_CLIP, "lite.studio.delete"));
                    e.push(Entry::Separator);
                    break 'what;
                }
                let beat = (self.arranger_at(x, y).0 * 4.0).round() / 4.0;
                self.menu_at = (beat, i as usize);
                // Where "Split here" would cut.
                self.set_cut(cx, Some((i as usize, beat)));
                e.push(it(SPLIT_HERE, "plugin.studio.ctx.splitHere", "ui/scissors"));
                e.push(it(DUPLICATE, "plugin.studio.ctx.duplicateClip", "ui/copy"));
                e.push(copy(false));
                e.push(it(CUT, "plugin.browser.pageMenu.cut", "ui/scissors"));
                if self.arr.clips[i as usize].audio.is_none() {
                    e.push(it(COPY_NOTES, "lite.studio.notes.copy", "ui/copy"));
                    e.push(it(PASTE_NOTES, "lite.studio.notes.paste", "ui/clipboard"));
                    if self.voice().is_some_and(|v| !v.midi.is_empty()) {
                        e.push(it(WRITE_FX, "lite.studio.notes.write", "ui/pencil"));
                    }
                    e.push(own(self.arr.clips[i as usize].pattern.own_sound));
                    e.push(it(TO_LAUNCHER, "plugin.studio.clip.sendToLauncher", "ui/launcher"));
                } else {
                    e.push(it(SLICE, "lite.studio.sample.slice", "ui/grid"));
                }
                e.push(bad(DELETE_CLIP, "plugin.studio.ctx.deleteClip"));
                e.push(Entry::Separator);
            }
            Some(Hit::Cell(tr, s) | Hit::CellPlay(tr, s)) if self.lch.clip(tr as usize, s as usize).is_some() => {
                self.select_clip(cx, Sel::Lch(tr as usize, s as usize));
                e.push(it(COPY_NOTES, "lite.studio.notes.copy", "ui/copy"));
                e.push(it(PASTE_NOTES, "lite.studio.notes.paste", "ui/clipboard"));
                if self.voice().is_some_and(|v| !v.midi.is_empty()) {
                    e.push(it(WRITE_FX, "lite.studio.notes.write", "ui/pencil"));
                }
                e.push(own(self.pattern().is_some_and(|p| p.own_sound)));
                e.push(it(TO_ARRANGER, "plugin.studio.clip.sendToArrangement", "ui/arranger"));
                e.push(bad(DELETE_CLIP, "plugin.studio.clip.remove"));
                e.push(Entry::Separator);
            }
            Some(Hit::Head(i) | Hit::Field(F::Track(i))) => {
                self.menu_at.1 = i as usize;
                e.push(it(RENAME, "plugin.studio.ctx.renameTrack", "ui/pencil"));
                e.push(it(GROUP, "lite.studio.bus.put", "ui/folder-plus"));
                e.push(bad(REMOVE_TRACK, "plugin.studio.track.remove"));
                e.push(Entry::Separator);
            }
            Some(Hit::LaunchHead(i) | Hit::Field(F::LaunchTrack(i))) => {
                self.menu_at.1 = i as usize;
                e.push(it(RENAME_LOOP, "plugin.studio.ctx.renameTrack", "ui/pencil"));
                e.push(bad(REMOVE_LOOP, "plugin.studio.track.remove"));
                e.push(Entry::Separator);
            }
            Some(Hit::Knob(P::To(tr, n))) => {
                let Some(s) = self.arr.tracks.get(tr as usize).and_then(|t| t.to.get(n as usize)) else { return };
                self.menu_at = (n as f64, tr as usize);
                e.push(it(SEND_PRE, if s.pre { "lite.studio.bus.after" } else { "lite.studio.bus.before" }, "ui/swap-vertical"));
                e.push(bad(SEND_REMOVE, "lite.studio.bus.remove"));
                e.push(Entry::Separator);
            }
            Some(Hit::Knob(P::ModTo(tr, m, k))) => {
                self.menu_at = (m as f64 * 256.0 + k as f64, tr as usize);
                e.push(bad(MOD_REMOVE, "lite.studio.mod.remove"));
                e.push(Entry::Separator);
            }
            Some(Hit::Roll) => {
                self.in_editor = true;
                let lx = self.view(V::Detail).local(Zone::Main, x, y).0;
                self.menu_at = (self.cell_at(lx), 0);
                if let Some((i, _)) = self.hover_cell(x, y) {
                    if !self.picked_notes().contains(&i) {
                        self.pick_notes(cx, vec![i]);
                    }
                }
                let some = !self.picked_notes().is_empty();
                e.push(copy(!some));
                if some {
                    e.push(it(CUT, "plugin.browser.pageMenu.cut", "ui/scissors"));
                }
                e.push(it(PASTE_HERE, "plugin.browser.pageMenu.paste", "ui/clipboard"));
                if self.voice().is_some_and(|v| !v.midi.is_empty()) {
                    e.push(it(WRITE_FX, "lite.studio.notes.write", "ui/pencil"));
                }
                e.push(it(SELECT_ALL, "plugin.browser.pageMenu.selectAll", "ui/select-all"));
                if some {
                    e.push(bad(DELETE_NOTE, "lite.studio.delete"));
                }
                e.push(Entry::Separator);
            }
            Some(Hit::Steps) => {
                // Of a row, its drum.
                if let Some((row, _)) = self.hover_cell(x, y) {
                    self.voice = row;
                    self.relayout_view(cx, V::Detail);
                }
                (self.in_editor, self.note) = (true, None);
                e.push(it(COPY_NOTES, "lite.studio.notes.copy", "ui/copy"));
                e.push(it(PASTE_NOTES, "lite.studio.notes.paste", "ui/clipboard"));
                if self.voice().is_some_and(|v| !v.midi.is_empty()) {
                    e.push(it(WRITE_FX, "lite.studio.notes.write", "ui/pencil"));
                }
                e.push(Entry::Separator);
            }
            Some(Hit::Lane(tr)) if self.arr.tracks.get(tr as usize).is_some_and(|t| t.kind != BUS) => {
                let snap = self.scale.snap();
                self.menu_at = (self.arranger_at(x, y).0, tr as usize);
                self.menu_at.0 = (self.menu_at.0 / snap).floor() * snap;
                if self.arr.tracks.get(tr as usize).is_some_and(edit::is_played) {
                    e.push(it(ADD_CLIP, "plugin.studio.track.addClip", "ui/plus"));
                }
                e.push(it(PASTE_CLIPS, "plugin.browser.pageMenu.paste", "ui/clipboard"));
                e.push(Entry::Separator);
            }
            _ => {}
            }
        }
        e.push(it(SAVE, "plugin.studio.ctx.saveProject", "ui/save"));
        e.push(Entry::Item(MenuItem::new(BROWSER, t(if self.browser_open { "plugin.studio.ctx.closeBrowser" } else { "plugin.studio.ctx.openBrowser" }), "ui/search")));
        self.menu = Some(ContextMenu::at(&*self.text.borrow(), e, x, y, (self.w, self.h)));
        cx.mark(self.win);
    }

    fn menu_item(&mut self, cx: &mut Cx<Self>, id: u32) {
        let (beat, i) = self.menu_at;
        self.set_cut(cx, None);
        if let Some(n) = id.checked_sub(crate::face::MENU) {
            if let Some(a) = self.board_actions().get(n as usize) {
                self.press(cx, a.0, 0.0, 0.0);
            }
            return;
        }
        match id {
            ADD_CLIP => self.add_clip_at(cx, i, beat),
            PLAY => self.toggle_play(cx),
            SPLIT_HERE => self.split_at(cx, i, beat),
            DUPLICATE => self.duplicate(cx),
            DELETE_CLIP => self.delete_selected(cx),
            SLICE => self.slice_clip(cx, i),
            OWN_SOUND => {
                self.with_pattern(|p| p.own_sound = true);
                self.changed(cx);
                self.show_page(cx, Page::Devices);
            }
            TRACK_SOUND => self.rejoin(cx),
            TO_LAUNCHER => {
                if let Some(c) = self.arr.clips.get(i) {
                    let name = edit::track_of(&self.arr, c).map_or_else(|| c.pattern.title.clone(), |t| self.arr.tracks[t].name.clone());
                    let p = TrackConfig { own_sound: false, ..c.pattern.clone() };
                    self.lch.send(&name, p);
                    self.launcher_changed(cx);
                    self.say(cx, t("plugin.studio.toast.sentToLauncher"), false);
                }
            }
            TO_ARRANGER => {
                let Some(p) = self.pattern().map(|p| TrackConfig { own_sound: false, ..p.clone() }) else { return };
                let name = match self.sel {
                    Sel::Lch(tr, _) => self.lch.tracks[tr].name.clone(),
                    _ => p.title.clone(),
                };
                // On the track of the same name when there is one.
                let to = self.arr.tracks.iter().position(|t| t.name == name && edit::is_played(t));
                match to {
                    Some(tr) => edit::add_clip(&mut self.arr, tr, p, &self.lens),
                    None => Some(edit::add_track(&mut self.arr, &name, p)),
                };
                self.changed(cx);
                self.say(cx, t("plugin.studio.toast.sentToArrangement"), false);
            }
            RENAME => {
                let name = self.arr.tracks.get(i).map_or(String::new(), |t| t.name.clone());
                self.edit_field(cx, F::Track(i as u8), &name);
            }
            RENAME_LOOP => {
                let name = self.lch.tracks.get(i).map_or(String::new(), |t| t.name.clone());
                self.edit_field(cx, F::LaunchTrack(i as u8), &name);
            }
            GROUP => {
                let out = self.arr.tracks.get(i).and_then(|t| t.out.clone());
                let Some(b) = self.new_bus() else { return };
                // In the group it was in, the new one takes its place.
                let id = self.arr.tracks[b].id.clone();
                self.arr.tracks[b].out = out;
                self.arr.tracks[i].out = Some(id);
                self.changed(cx);
            }
            SEND_PRE | SEND_REMOVE => {
                let n = beat as usize;
                let Some(t) = self.arr.tracks.get_mut(i).filter(|t| n < t.to.len()) else { return };
                if id == SEND_PRE {
                    t.to[n].pre = !t.to[n].pre;
                } else {
                    t.to.remove(n);
                }
                self.changed(cx);
            }
            MOD_REMOVE => {
                let (m, k) = (beat as usize / 256, beat as usize % 256);
                if let Some(m) = self.arr.tracks.get_mut(i).and_then(|t| t.mods.get_mut(m)).filter(|m| k < m.to.len()) {
                    m.to.remove(k);
                }
                self.changed(cx);
            }
            REMOVE_TRACK => self.press(cx, Hit::RemoveTrack(i as u8), 0.0, 0.0),
            REMOVE_LOOP => self.press(cx, Hit::LaunchRemove(i as u8), 0.0, 0.0),
            DELETE_NOTE => self.delete_picked_notes(cx),
            COPY => self.copy(),
            CUT => self.cut_picked(cx),
            COPY_NOTES => self.copy_notes(true),
            WRITE_FX => self.write_note_fx(cx),
            PASTE_NOTES => self.paste(cx, To::Notes(None)),
            PASTE_HERE => self.paste(cx, To::Notes(Some(beat))),
            PASTE_CLIPS => self.paste(cx, To::Clips { beat, track: i }),
            SELECT_ALL => self.pick_all(cx),
            SAVE => self.press(cx, Hit::Save, 0.0, 0.0),
            BROWSER => self.press(cx, Hit::Browser, 0.0, 0.0),
            _ => {}
        }
    }

    /* ── keys ── */

    fn prompt_event(&mut self, cx: &mut Cx<Self>, e: DialogEvent) {
        match e {
            DialogEvent::Submit => {
                if let Some(p) = self.prompt.take() {
                    let f = self.prompt_for;
                    self.set_field(cx, f, p.value());
                }
            }
            DialogEvent::Cancel => self.prompt = None,
            _ => {}
        }
        cx.mark(self.win);
    }

    pub fn on_key(&mut self, cx: &mut Cx<Self>, k: Key) {
        self.fresh();
        if self.face_key(cx, k) {
            return;
        }
        if let Some(p) = &mut self.prompt {
            let e = p.key(k);
            return self.prompt_event(cx, e);
        }
        if self.ask.is_some() {
            return match k.code {
                code::ESC => self.answer(cx, false),
                code::ENTER => self.answer(cx, true),
                _ => {}
            };
        }
        if let Some((_, field)) = &mut self.editing {
            match k.code {
                code::ESC => {
                    self.editing = None;
                    self.relayout(cx);
                }
                code::TAB => self.commit_field(cx),
                _ => match field.key(k) {
                    FieldEvent::Submit => self.commit_field(cx),
                    FieldEvent::Ignored => {}
                    _ => cx.mark(self.win),
                },
            }
            return;
        }
        if let Some(a) = self.songs.focus {
            return self.song_key(cx, a, k);
        }
        if self.search.focused {
            match k.code {
                code::ESC => {
                    if self.search.is_empty() && !self.browser_open {
                        self.search.focused = false;
                        return self.relayout(cx);
                    }
                    if self.search.is_empty() {
                        return self.close_browser(cx);
                    }
                    self.search.set("");
                    self.relayout(cx);
                }
                _ => match self.search.key(k) {
                    FieldEvent::Changed => {
                        self.views[V::Browser as usize].sy.jump(0.0);
                        self.stale = true;
                        self.mark(cx, self.view(V::Browser).area);
            self.mark(cx, self.view(V::Sounds).area);
                    }
                    FieldEvent::Moved => self.mark(cx, self.view(V::Browser).area),
                    _ => {}
                },
            }
            return;
        }
        if k.ctrl {
            match k.letter {
                Some('s') => self.press(cx, Hit::Save, 0.0, 0.0),
                Some('z') => self.undo(cx, !k.shift),
                Some('y') => self.undo(cx, false),
                Some('e') if k.shift => self.export(cx),
                Some('e') => {
                    if let Sel::Arr(i) = self.sel {
                        let b = (self.playhead_beat() * 4.0).round() / 4.0;
                        self.split_at(cx, i, b);
                    }
                }
                Some('d') => self.duplicate(cx),
                Some('a') => self.pick_all(cx),
                Some('c') => self.copy(),
                Some('x') => self.cut_picked(cx),
                Some('v') => self.paste(cx, To::After),
                Some('n') => self.new_project(cx, false),
                Some('o') => self.press(cx, Hit::Open, 0.0, 0.0),
                Some('f') => {
                    let tab = self.tab;
                    self.open_browser(cx, tab, crate::Browse::Plain);
                    self.search.focused = true;
                }
                _ => {}
            }
            return;
        }
        match k.code {
            code::ESC => {
                if self.close_popups(cx) {
                    self.set_cut(cx, None);
                } else if self.note.take().is_some() {
                    self.mark(cx, self.view(V::Detail).area);
                } else if self.picked_clips().len() > 1 {
                    self.pick_clips(cx, Vec::new());
                } else if self.connect.is_some() || self.cutting {
                    self.set_cut(cx, None);
                    (self.connect, self.cutting) = (None, false);
                    self.relayout(cx);
                } else if self.piano.open {
                    self.toggle_piano(cx);
                } else if self.insert.is_some() && self.page == Page::Mixer {
                    self.press(cx, Hit::InsertClose, 0.0, 0.0);
                } else if self.browser_open && !self.panes.is_stacked() {
                    self.close_browser(cx);
                } else if self.panes.is_stacked() && self.panes.top() != Pane::Body {
                    self.press(cx, Hit::Back, 0.0, 0.0);
                }
            }
            code::DELETE | code::BACKSPACE if self.is_maker() => {
                if let Some(i) = self.maker.module {
                    self.remove_module(cx, i);
                }
            }
            code::DELETE | code::BACKSPACE => {
                if !self.editor_has_keys() {
                    self.delete_selected(cx);
                } else if !self.picked_notes().is_empty() {
                    self.delete_picked_notes(cx);
                }
            }
            code::ENTER => {
                self.start_beat = 0.0;
                if self.player.is_playing() {
                    self.play(cx, 0.0);
                } else {
                    self.shown.time.clear();
                    self.follow(cx);
                    self.relayout(cx);
                }
            }
            code::LEFT if self.piano.open => self.piano_arrow(cx, -1, 0.0),
            code::RIGHT if self.piano.open => self.piano_arrow(cx, 1, 0.0),
            code::UP if self.piano.open => self.piano_arrow(cx, 0, 0.05),
            code::DOWN if self.piano.open => self.piano_arrow(cx, 0, -0.05),
            code::LEFT | code::RIGHT | code::UP | code::DOWN if self.editor_has_keys() && self.is_roll() && self.note.is_some() => {
                let far = if k.shift && !self.is_hits() { self.octave_steps() } else { 1 };
                let by = match k.code {
                    code::LEFT => (-self.unit(), 0),
                    code::RIGHT => (self.unit(), 0),
                    code::UP => (0.0, far),
                    _ => (0.0, -far),
                };
                self.nudge_notes(cx, by);
            }
            _ if k.ch == Some(' ') => self.toggle_play(cx),
            _ => match k.letter {
                Some('l') => self.press(cx, Hit::Loop, 0.0, 0.0),
                Some('c') => self.press(cx, Hit::Cut, 0.0, 0.0),
                Some('z') => self.press(cx, Hit::ZoomFit, 0.0, 0.0),
                Some('r') => self.toggle_record(cx),
                Some('q') => self.snap(cx),
                Some(c @ ('m' | 's')) if self.body != Body::Launcher => {
                    if let Some(t) = self.arr_clip().and_then(|c| edit::track_of(&self.arr, c)) {
                        if c == 'm' {
                            self.mute(cx, t);
                        } else {
                            self.solo(cx, t);
                        }
                    }
                }
                _ => {}
            },
        }
    }
}

/// A dial's place as the parameter's value.
fn undial(d: &lite_ui::dial::Dial, log: bool) -> f64 {
    if !log {
        // The dial's f32 in the parameter's own steps.
        return (d.value() as f64 * 1e5).round() / 1e5;
    }
    let v = (d.value() as f64).exp();
    // Three figures are what a frequency needs.
    let k = 10f64.powf(v.abs().max(1e-9).log10().floor() - 2.0);
    (v / k).round() * k
}

fn lane_value(y: f32, h: f32, min: f64, max: f64) -> f64 {
    let v = min + (1.0 - ((y - 5.0) / h).clamp(0.0, 1.0)) as f64 * (max - min);
    // Hundredths of small ranges, whole numbers of large ones.
    let k = if max - min > 100.0 { 1.0 } else { 100.0 };
    ((v * k).round() / k).clamp(min, max)
}

/// The rhythm a voice's notes make.
fn rhythm_now(v: &lite_studio_core::engine::VoiceConfig, steps: u32) -> String {
    let mut c = v.clone();
    edit::rhythm_from_notes(&mut c, steps);
    c.rhythm
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_ui::dial::Dial;

    #[test]
    fn dials_give_back_clean_values() {
        let mut d = Dial::new(0.0, 1.0, 0.01, 0.0);
        d.set(0.35);
        assert_eq!(undial(&d, false), 0.35);
        let mut d = Dial::new(20f32.ln(), 20000f32.ln(), 0.0, 2000f32.ln());
        d.set(1234.5f32.ln());
        assert_eq!(undial(&d, true), 1230.0);
        d.set(20000f32.ln());
        assert_eq!(undial(&d, true), 20000.0);
    }

    #[test]
    fn lane_heights_are_values() {
        assert_eq!([lane_value(5.0, 30.0, 0.0, 2.0), lane_value(20.0, 30.0, 0.0, 2.0), lane_value(99.0, 30.0, -1.0, 1.0)], [2.0, 1.0, -1.0]);
        assert_eq!(lane_value(20.0, 30.0, 20.0, 20000.0), 10010.0);
    }
}
