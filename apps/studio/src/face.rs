//! Studio's other face, in the experimental session (docs/boards.md): the song has the
//! window; what one does with a clip (its notes, its sound, the mix) stands beside the one
//! touched, the rest comes from the song's name on the thread of its changes
//! ([`lite_ui::loom`]). A song that stops short has an ending in fog after it. A widget
//! that grows holds the same pages the bar and the panel open elsewhere: the mixer, the
//! piano roll, the devices, the launcher, SynthMe and WaveMe, the browser. Which one has
//! grown always follows from what is open, so everything that opens a page opens it here.

use std::collections::VecDeque;
use std::time::Instant;

use lite_studio_core::edit::{self, kind_label, Launcher};
use lite_studio_core::engine::{Arrangement, ArrangementClip, TrackConfig};
use lite_studio_core::{ending, share, voices};
use lite_ui::app::{App as _, Cx, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::color::{fade, mix};
use lite_ui::geom::inside;
use lite_ui::loom::{Fog, Grow, Knot, Look, Loom, Mark, Out, Pen, Tile, AMBER, BLUE, CORAL, GREEN, PINK, TEAL, VIOLET};
use lite_ui::menu::{ContextMenu, Entry, Item as MenuItem};
use lite_ui::{fader, icon, keys::code, Canvas, Key, Text, Weight, R};

use crate::history::DEEP;
use crate::paint::{dial_of, track_color};
use crate::ui::*;
use crate::views::STRIP_H;
use crate::{Body, Page, Sel, Studio, V, VIEWS};

/// The session that has this face says so.
const ASKED: &str = "LITE_LOOM";
/// The name of a large widget, over what it holds.
const HEAD: f32 = 52.0;
/// The song beside a widget that has grown: no name, all lanes.
const LOW: f32 = 14.0;
/// The live effects under the launcher need this much of it.
const DJ_H: f32 = 244.0;
/// The rows of the menu, after those of the other menus.
pub const MENU: u32 = 1000;

const SONG: Tile = Tile::main("song", [0.0, 0.0, 4.0, 3.0], TEAL).grows(Grow::Beside(&["play", "mix", "notes", "sound"]));
const PLAY: Tile = Tile::tool("play", [4.0, 3.0, 1.0, 1.0], TEAL).filled().calm().stays().grows(Grow::Places(&[("song", [0.0, 0.0, 3.6, 4.0]), ("play", [3.6, 0.0, 1.4, 4.0])]));
const MIX: Tile = Tile::tool("mix", [1.0, 3.0, 1.0, 1.0], AMBER).grows(Grow::Places(&[("song", [0.0, 0.0, 4.0, 1.5]), ("play", [4.0, 0.0, 1.0, 1.5]), ("mix", [0.0, 1.5, 5.0, 2.5])]));
const NOTES: Tile = Tile::tool("notes", [2.0, 3.0, 1.0, 1.0], TEAL).grows(Grow::Places(&[("song", [0.0, 0.0, 4.0, 1.25]), ("play", [4.0, 0.0, 1.0, 1.25]), ("notes", [0.0, 1.25, 5.0, 2.75])]));
const SOUND: Tile = Tile::tool("sound", [3.0, 3.0, 1.0, 1.0], PINK).grows(Grow::Places(&[("song", [0.0, 0.0, 4.0, 1.25]), ("play", [4.0, 0.0, 1.0, 1.25]), ("sound", [0.0, 1.25, 5.0, 2.75])]));
const LOOPS: Tile = Tile::tool("loops", [4.0, 3.0, 1.0, 1.0], VIOLET).grows(Grow::Beside(&["play", "mix", "notes", "sound"]));
/// The launcher beside the arranger.
const BOTH: Tile = Tile { grow: Grow::Places(&[("song", [0.0, 0.0, 2.5, 4.0]), ("loops", [2.5, 0.0, 2.5, 4.0])]), ..LOOPS };
/// Only there when they are open.
const FILES: Tile = Tile::tool("files", [0.0; 4], GREEN).grows(Grow::Places(&[("files", [0.0, 0.0, 1.7, 4.0]), ("song", [1.7, 0.0, 3.3, 3.0]), ("play", [1.7, 3.0, 1.1, 1.0]), ("mix", [2.8, 3.0, 1.1, 1.0]), ("sound", [3.9, 3.0, 1.1, 1.0])]));
const MAKER: Tile = Tile::tool("maker", [0.0; 4], PINK).grows(Grow::Places(&[("maker", [0.0, 0.0, 5.0, 4.0])]));

/// All that can be done with the song.
const DO: Tile = Tile::tool("do", [4.0, 0.0, 1.5, 1.0], BLUE);
/// What stands beside a clip, a track, the name of the song.
const OF_CLIP: [&str; 3] = ["notes", "sound", "mix"];
const OF_TRACK: [&str; 2] = ["mix", "sound"];
const OF_SONG: [&str; 3] = ["do", "mix", "loops"];

/// An ending for a song that stops short ([`lite_studio_core::ending`]).
pub struct Ending {
    /// The song with it: its clips are those from `first` on.
    pub arr: Arrangement,
    first: usize,
    way: usize,
    /// It is part of the song, and can still be taken back.
    kept: bool,
}

pub struct Face {
    pub loom: Loom<Hit>,
    text: Text,
    last: Instant,
    /// What was done, a point for each state the history has.
    steps: VecDeque<Knot>,
    /// The project at the last point, to say what changed since.
    before: (Arrangement, Launcher),
    /// The widget whose control is being dragged.
    held: Option<&'static str>,
    /// Where a page was pressed.
    pressed: Option<(f32, f32)>,
}

impl Face {
    pub fn wanted() -> Option<Face> {
        std::env::var_os(ASKED).filter(|v| v == "1")?;
        let look = Look::load();
        look.dress(TEAL);
        Some(Face { loom: Loom::new(look).with_all(), text: Text::new(), last: Instant::now(), steps: VecDeque::new(), before: (edit::blank(""), Launcher::default()), held: None, pressed: None })
    }
}

/// What a clip is called.
fn clip_name(a: &Arrangement, c: &ArrangementClip) -> String {
    let own = c.audio.as_ref().map_or(&c.pattern.title, |f| &f.name);
    if own.trim().is_empty() || own == "Untitled" {
        return edit::track_of(a, c).map_or(String::new(), |t| a.tracks[t].name.clone());
    }
    own.clone()
}

/// The voice whose sound is another one, if that is what changed.
fn other_sound(a: &TrackConfig, b: &TrackConfig) -> Option<String> {
    a.voices.iter().zip(&b.voices).find(|(x, y)| share::sound_of(x) != share::sound_of(y)).map(|(_, y)| kind_label(&y.kind).to_string())
}

/// What a change is about, in a word or two, and the color of the widget it is made in.
fn called(a: &(Arrangement, Launcher), b: &(&Arrangement, &Launcher)) -> Knot {
    let knot = |name: &str, hue: u32| Knot { name: name.to_string(), hue };
    let ((a, la), (b, lb)) = (a, b);
    if a.tracks.len() != b.tracks.len() {
        let (most, least) = if a.tracks.len() > b.tracks.len() { (a, *b) } else { (*b, a) };
        let it = most.tracks.iter().find(|t| !least.tracks.iter().any(|x| x.id == t.id));
        return knot(it.map_or("", |t| &t.name), TEAL);
    }
    if a.bpm != b.bpm {
        return knot(&format!("{} BPM", crate::params::number((b.bpm * 100.0).round() / 100.0)), CORAL);
    }
    if a.clips.len() != b.clips.len() {
        let (most, least) = if a.clips.len() > b.clips.len() { (a, *b) } else { (*b, a) };
        let it = most.clips.iter().find(|c| !least.clips.iter().any(|x| x.uid == c.uid));
        return knot(&it.map_or(String::new(), |c| clip_name(most, c)), TEAL);
    }
    if let Some((x, y)) = a.clips.iter().zip(&b.clips).find(|(x, y)| x != y) {
        if let Some(s) = other_sound(&x.pattern, &y.pattern) {
            return knot(&s, PINK);
        }
        return knot(&clip_name(b, y), TEAL);
    }
    if let Some((_, y)) = a.tracks.iter().zip(&b.tracks).find(|(x, y)| x != y) {
        return knot(&y.name, AMBER);
    }
    if a.title != b.title {
        return knot(&b.title, TEAL);
    }
    if a != *b {
        return knot(t("plugin.studio.mixer.mainGain"), AMBER);
    }
    if let Some((_, y)) = la.tracks.iter().zip(&lb.tracks).find(|(x, y)| x != y) {
        return knot(&y.name, VIOLET);
    }
    knot(t("plugin.studio.mixer.launcher"), VIOLET)
}

fn t(k: &'static str) -> &'static str {
    lite_ui::i18n::t(k)
}

/// The levels that show in the small mixer.
const MOST: usize = 8;

impl Studio {
    /// The widget that holds what is open.
    fn open_widget(&self) -> Option<&'static str> {
        if self.browser_open {
            return Some("files");
        }
        if self.is_maker() {
            return Some("maker");
        }
        match self.page {
            Page::Editor if self.detail_open => return Some("notes"),
            Page::Devices if self.detail_open => return Some("sound"),
            Page::Mixer if self.detail_open => return Some("mix"),
            _ => {}
        }
        if matches!(self.body, Body::Launcher | Body::Split) {
            return Some("loops");
        }
        self.face.as_ref().and_then(|f| f.loom.grown()).filter(|g| matches!(*g, "song" | "play"))
    }

    /// The views where their widgets are.
    pub fn lay_out_board(&mut self) {
        self.find_ending();
        let grown = self.open_widget();
        let Some(f) = &mut self.face else { return };
        // The panes of a narrow window are widgets here.
        self.panes.resize(1e5);
        let loops = if self.body == Body::Split { BOTH } else { LOOPS };
        f.loom.set(&[SONG, PLAY, MIX, NOTES, SOUND, loops, DO, FILES, MAKER]);
        f.loom.resize(self.w, self.h);
        if f.loom.grown() != grown {
            f.loom.grow(grown);
        }
        let k = f.loom.area("song").is_some();
        let song = f.loom.body("song", LOW);
        let body = grown.filter(|g| !matches!(*g, "song" | "play")).and_then(|g| f.loom.body(g, HEAD));
        f.loom.knots(f.steps.iter().cloned().collect(), self.history.at());
        self.song_seen = k;
        if self.shown.time.is_empty() {
            crate::actions::write_time(&mut self.shown.time, (self.start_beat * 4.0) as u64, self.start_beat * 60.0 / self.arr.bpm);
        }
        self.follow_arm();
        for v in VIEWS {
            self.views[v as usize].clear();
        }
        self.bar_items.clear();
        if self.is_maker() && self.made().is_none() {
            self.aim_maker();
        }
        let whole = |r: R| (r.0.round(), r.1.round(), r.2.round(), r.3.round());
        let (mut song, mut body) = (song.map(whole), body.map(whole));
        // The keys are under what is worked on.
        if self.piano.open {
            let keys = self.piano_h();
            let main = if grown == Some("files") { None } else { body.as_mut() };
            if let Some(r) = main.or(song.as_mut()).filter(|r| r.3 > keys + 60.0) {
                r.3 -= keys;
                let at = (r.0, r.1 + r.3, r.2, keys);
                self.build_piano(at);
            }
        }
        if let Some(r) = song {
            self.build_arranger(r);
        }
        match (grown, body) {
            (Some("files"), Some(r)) => self.build_browser(r),
            (Some("maker"), Some(r)) => self.build_maker(r),
            (Some("loops"), Some(mut r)) => {
                if self.page == Page::Dj && self.detail_open {
                    let low = DJ_H.min(r.3 * 0.6).round();
                    r.3 -= low + 6.0;
                    self.build_dj((r.0, r.1 + r.3 + 6.0, r.2, low));
                }
                self.build_launcher(r);
            }
            (Some("mix"), Some(r)) => self.build_mixer(r),
            (Some("notes" | "sound"), Some(r)) => {
                let h = self.build_tools((r.0, r.1, r.2, STRIP_H));
                let r = (r.0, r.1 + h, r.2, r.3 - h);
                if grown == Some("notes") { self.build_editor(r) } else { self.build_devices(r) }
            }
            _ => {}
        }
        self.place_ask();
        let text = self.text.borrow();
        if let Some(p) = &mut self.prompt {
            p.layout(&text, self.w, self.h);
        }
    }

    /* ── the thread ── */

    /// Another project: one point.
    pub fn face_begun(&mut self) {
        if let Some(f) = &mut self.face {
            f.steps = VecDeque::from([Knot { name: self.arr.title.clone(), hue: TEAL }]);
            f.before = (self.arr.clone(), self.lch.clone());
        }
    }

    /// An edit was taken in the history; `at`: the place it was made from.
    pub fn face_edited(&mut self, at: usize) {
        let Some(f) = &mut self.face else { return };
        let now = (&self.arr, &self.lch);
        f.steps.truncate(at + 1);
        f.steps.push_back(called(&f.before, &now));
        while f.steps.len() > DEEP + 1 {
            f.steps.pop_front();
        }
        f.before = (self.arr.clone(), self.lch.clone());
    }

    /// The history went to another of its states.
    pub fn face_moved(&mut self) {
        if let Some(f) = &mut self.face {
            f.before = (self.arr.clone(), self.lch.clone());
        }
    }

    /// The points, kept while the same project is read again.
    pub fn face_points(&self) -> VecDeque<Knot> {
        self.face.as_ref().map(|f| f.steps.clone()).unwrap_or_default()
    }

    pub fn face_kept(&mut self, points: VecDeque<Knot>) {
        if let Some(f) = &mut self.face {
            f.steps = points;
        }
    }

    /// Words for the assistant are being written.
    pub fn board_writes(&self) -> bool {
        self.face.as_ref().is_some_and(|f| f.loom.writing())
    }

    /// Where the readout is, on the board.
    pub fn say_rect(&self) -> Option<R> {
        self.face.as_ref().map(|f| f.loom.say_area())
    }

    /* ── hands ── */

    fn over_face(&self) -> bool {
        self.menu.is_some() || self.select.is_some() || self.ask.is_some() || self.prompt.is_some()
    }

    /// Over one of the pages: the pointer is theirs.
    fn on_live(&self, x: f32, y: f32) -> bool {
        self.face.as_ref().is_some_and(|f| !f.loom.growing()) && VIEWS.iter().any(|v| self.view(*v).is_shown() && inside(self.view(*v).area, x, y))
            && !self.face.as_ref().is_some_and(|f| f.loom.covers(x, y))
    }

    /// The pointer on the board; false: it is for what stands on it, or over it.
    pub fn face_pointer(&mut self, cx: &mut Cx<Self>, ev: &Pointer) -> bool {
        self.face_touch(cx, ev);
        let Some(f) = &mut self.face else { return false };
        let holding = f.loom.holding();
        if self.drag.is_some() {
            // Something small is turned: the page's own hands do it, to the end.
            if holding && matches!(ev, Pointer::Release { .. }) {
                f.loom.pointer(ev);
            }
            let area = f.held.and_then(|id| f.loom.area(id));
            if let (Pointer::Motion { .. } | Pointer::Release { .. }, Some(r)) = (ev, area) {
                cx.mark_area(self.win, r);
            }
            return false;
        }
        if self.over_face() {
            let f = self.face.as_mut().filter(|f| f.loom.holding() && matches!(ev, Pointer::Release { .. }));
            // The press that opened it ends under it.
            let Some(f) = f else { return false };
            f.loom.pointer(ev);
            self.face_marks(cx);
            return true;
        }
        let at = match *ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } | Pointer::Release { x, y, .. } => (x, y),
            Pointer::Scroll { .. } => cx.pointer().map_or((-1.0, -1.0), |p| (p.1, p.2)),
            Pointer::Leave => (-1.0, -1.0),
        };
        self.anchor = (at.0, at.1, 1.0, 1.0);
        self.fresh();
        if !holding && self.on_live(at.0, at.1) {
            if let Some(f) = &mut self.face {
                f.loom.see(ev);
            }
            self.face_marks(cx);
            return false;
        }
        if let Pointer::Release { button: BTN_RIGHT, x, y } = *ev {
            self.board_menu(cx, x, y);
            return true;
        }
        let Some(f) = &self.face else { return false };
        let under = f.loom.under(at.0, at.1);
        if matches!(ev, Pointer::Press { .. }) {
            // Pressing elsewhere takes in what was being typed.
            self.commit_field(cx);
            self.search.focused = false;
            if self.songs.focus.is_some() {
                self.song_focus(cx, None);
            }
        }
        if !holding {
            self.board_hover(cx, under);
        }
        let Some(f) = &mut self.face else { return false };
        let was = f.loom.grown();
        let out = f.loom.pointer(ev);
        self.face_grew(cx, was);
        if let Some(o) = out {
            self.face_out(cx, o, at);
        }
        self.face_marks(cx);
        true
    }

    /// Nothing of the pages is under the pointer: what the tool there does is said.
    fn board_hover(&mut self, cx: &mut Cx<Self>, under: Option<Hit>) {
        for k in self.fx.hover(None) {
            self.mark_hit(cx, k);
        }
        self.start_fades();
        let said = under.map_or(String::new(), |h| match h {
            Hit::Knob(p) | Hit::Fader(p) => self.say_value(p),
            Hit::Mixer => String::new(),
            h => self.name(h),
        });
        if said != self.readout {
            self.set_readout(cx, said);
        }
    }

    fn face_marks(&mut self, cx: &mut Cx<Self>) {
        let Some(f) = &mut self.face else { return };
        for r in f.loom.dirty() {
            cx.mark_area(self.win, r);
        }
    }

    /// The tools come beside the clip or the track that was touched, and go with a touch
    /// elsewhere.
    fn face_touch(&mut self, cx: &mut Cx<Self>, ev: &Pointer) {
        let (x, y, down) = match *ev {
            Pointer::Press { x, y, button: BTN_LEFT, .. } => (x, y, true),
            Pointer::Release { x, y, button: BTN_LEFT, .. } => (x, y, false),
            _ => return,
        };
        let live = !self.over_face() && self.on_live(x, y);
        let Some(f) = &mut self.face else { return };
        if down {
            f.pressed = live.then_some((x, y));
            return;
        }
        let Some(p) = f.pressed.take().filter(|p| live && (p.0 - x).hypot(p.1 - y) < 5.0) else { return };
        if f.loom.grown().is_some() {
            return;
        }
        let v = self.view(V::Arr);
        let m = v.zone_rect(Zone::Main);
        let over = v.at(p.0, p.1).and_then(|i| match i.hit? {
            Hit::Clip(k) | Hit::ClipStart(k) | Hit::ClipEnd(k) => {
                let r = v.items.iter().find(|i| i.hit == Some(Hit::Clip(k))).map(|i| v.placed(i))?;
                let x = r.0.max(m.0);
                Some(((x, r.1, (r.0 + r.2).min(m.0 + m.2) - x, r.3), &OF_CLIP[..]))
            }
            Hit::Head(_) => Some((v.placed(i), &OF_TRACK[..])),
            _ => None,
        });
        let Some(f) = &mut self.face else { return };
        match over {
            Some((r, tools)) => f.loom.touched(r, tools),
            None => f.loom.untouched(),
        }
        self.relayout(cx);
        self.face_marks(cx);
    }

    /// The tools of the song come beside its name on the thread; those there go.
    fn face_tools(&mut self, cx: &mut Cx<Self>) {
        let Some(f) = &mut self.face else { return };
        let was = f.loom.grown();
        if f.loom.has_tools() || was.is_some() {
            f.loom.grow(None);
            f.loom.untouched();
        } else {
            f.loom.touched(f.loom.names_area(), &OF_SONG);
        }
        self.face_grew(cx, was);
        self.relayout(cx);
        self.face_marks(cx);
    }

    /// Another widget has grown by hand, or none: what it holds opens with it.
    fn face_grew(&mut self, cx: &mut Cx<Self>, was: Option<&'static str>) {
        let now = self.face.as_ref().and_then(|f| f.loom.grown());
        if now == was {
            return;
        }
        match now {
            None => match was {
                Some("files") => self.close_browser(cx),
                Some("maker") => self.leave_page(cx),
                Some("loops") => {
                    self.body = Body::Arranger;
                    if self.page == Page::Dj {
                        (self.page, self.detail_open) = (Page::Editor, false);
                    }
                }
                _ => self.detail_open = false,
            },
            Some(id) => {
                if self.browser_open {
                    self.close_browser(cx);
                }
                if self.is_maker() {
                    self.leave_page(cx);
                }
                match id {
                    "notes" => self.show_page(cx, Page::Editor),
                    "sound" => self.show_page(cx, Page::Devices),
                    "mix" => self.show_page(cx, Page::Mixer),
                    "loops" => {
                        self.body = Body::Launcher;
                        let room = self.face.as_ref().and_then(|f| f.loom.body("loops", HEAD)).is_some_and(|r| r.3 > 460.0);
                        (self.page, self.detail_open) = (if room { Page::Dj } else { Page::Editor }, room);
                    }
                    _ => {
                        self.body = Body::Arranger;
                        self.detail_open = false;
                    }
                }
            }
        }
        self.relayout(cx);
        cx.mark(self.win);
    }

    /// SynthMe or WaveMe is left for the page it was opened from.
    fn leave_page(&mut self, cx: &mut Cx<Self>) {
        self.search.set("");
        self.leave_maker(cx);
        self.body = if matches!(self.sel, Sel::Lch(..)) { Body::Launcher } else { Body::Arranger };
    }

    /// A key on the board; false: it is for the pages.
    pub fn face_key(&mut self, cx: &mut Cx<Self>, k: Key) -> bool {
        let Some(f) = &self.face else { return false };
        if self.over_face() || self.editing.is_some() || self.search.focused || self.songs.focus.is_some() {
            return false;
        }
        let was = f.loom.grown();
        if !f.loom.takes(&k) {
            let own = match k.code {
                // First what is chosen or half done, then the widget goes back.
                code::ESC => self.note.is_some() || self.picked_clips().len() > 1 || self.connect.is_some() || self.cutting || self.piano.open && !self.maker.keys || self.insert.is_some() && was == Some("mix"),
                code::LEFT | code::RIGHT | code::UP | code::DOWN => self.piano.open || self.editor_has_keys() && self.is_roll() && self.note.is_some(),
                code::DELETE | code::BACKSPACE | code::ENTER => true,
                // Letters alone are words for the assistant: with Alt they are commands.
                _ => k.ctrl || k.alt || k.ch == Some(' '),
            };
            if own {
                return false;
            }
        }
        let Some(f) = &mut self.face else { return false };
        let Ok(out) = f.loom.key(&k) else { return true };
        self.face_grew(cx, was);
        if let Some(o) = out {
            self.face_out(cx, o, (0.0, 0.0));
        }
        self.face_marks(cx);
        true
    }

    fn face_out(&mut self, cx: &mut Cx<Self>, out: Out<Hit>, (x, y): (f32, f32)) {
        match out {
            Out::Say(s) => ask_chat(&s),
            Out::All => {
                let v = self.window_menu(self.win);
                if let Some(f) = &mut self.face {
                    f.loom.everything(&v);
                }
            }
            Out::Run(n) => self.window_menu_run(cx, self.win, n),
            Out::Other(_) => self.face_tools(cx),
            Out::Press(Hit::Ending(n), _) => self.decide_ending(cx, n),
            Out::Go(i) => self.go_to(cx, i),
            Out::Press(Hit::Field(F::Bpm), part) => self.slide_bpm(cx, part.0, false),
            Out::Drag(Hit::Field(F::Bpm), part, done) => self.slide_bpm(cx, part.0, done),
            Out::Press(Hit::Fader(p), part) => self.slide_level(cx, p, part.1, false),
            Out::Drag(Hit::Fader(p), part, done) => self.slide_level(cx, p, part.1, done),
            Out::Press(Hit::More, _) => self.board_menu(cx, x, y),
            Out::Press(h, _) => {
                let id = self.face.as_ref().and_then(|f| ["sound", "notes", "loops"].into_iter().find(|id| f.loom.area(id).is_some_and(|r| inside(r, x, y))));
                if let Some(f) = &mut self.face {
                    f.held = id;
                }
                let double = self.twice(h);
                match h {
                    // The live effects under the launcher come and go.
                    Hit::Page(3) if self.page == Page::Dj && self.detail_open => {
                        (self.page, self.detail_open) = (Page::Editor, false);
                        self.relayout(cx);
                    }
                    h => self.grab(cx, h, x, y, double),
                }
            }
            Out::Drag(..) => {}
        }
    }

    fn slide_bpm(&mut self, cx: &mut Cx<Self>, part: f32, done: bool) {
        if !done {
            self.set_bpm((40.0 + part.clamp(0.0, 1.0) as f64 * 200.0).round());
            self.shown.time.clear();
            if let Some(r) = self.face.as_ref().and_then(|f| f.loom.area("play")) {
                cx.mark_area(self.win, r);
            }
            return;
        }
        self.changed(cx);
    }

    fn slide_level(&mut self, cx: &mut Cx<Self>, p: P, part: f32, done: bool) {
        if done {
            self.changed(cx);
            return self.set_readout(cx, String::new());
        }
        let v = fader::gain(1.0 - part);
        // Zero decibels hold a little.
        let v = if (fader::to_db(v)).abs() < 0.7 { 1.0 } else { v };
        self.set_value(p, v as f64);
        self.version += 1;
        self.player.sync(&self.arr);
        self.set_readout(cx, self.say_value(p));
        if let Some(r) = self.face.as_ref().and_then(|f| f.loom.area("mix")) {
            cx.mark_area(self.win, r);
        }
    }

    /// What the bar has elsewhere and no widget shows.
    pub fn board_actions(&self) -> Vec<(Hit, &'static str, &'static str)> {
        let shown = |h: &Hit| matches!(h, Hit::Undo | Hit::Redo | Hit::Play | Hit::Record | Hit::CountIn | Hit::Loop | Hit::Metronome | Hit::Mixer | Hit::View(0 | 1));
        self.actions().into_iter().filter(|a| !shown(&a.id)).map(|a| (a.id, a.label, a.glyph)).collect()
    }

    /// The same, each by its picture.
    fn board_tools(&self) -> Vec<(Hit, &'static str, String, bool, bool)> {
        let off = |h: Hit| h == Hit::Undo && !self.history.can(true) || h == Hit::Redo && !self.history.can(false);
        let mut v = vec![(Hit::Browser, "ui/search")];
        v.extend(self.actions().iter().filter(|a| !a.in_menu && !matches!(a.id, Hit::Play | Hit::Record | Hit::CountIn | Hit::Loop | Hit::Metronome | Hit::Mixer | Hit::View(_))).map(|a| (a.id, a.glyph)));
        v.push((Hit::More, "ui/more"));
        v.into_iter().map(|(h, i)| (h, i, self.name(h), h == Hit::PianoOpen && self.piano.open, off(h))).collect()
    }

    fn board_menu(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        self.anchor = (x, y, 1.0, 1.0);
        let e = self.board_actions().into_iter().enumerate().map(|(i, a)| Entry::Item(MenuItem::new(MENU + i as u32, a.1, a.2))).collect();
        self.menu = Some(ContextMenu::at(&*self.text.borrow(), e, x, y, (self.w, self.h)));
        cx.mark(self.win);
    }

    /* ── time ── */

    pub fn face_tick(&mut self, cx: &mut Cx<Self>) {
        let sounding = self.is_sounding();
        let Some(f) = &mut self.face else { return };
        let dt = f.last.elapsed().as_secs_f32();
        // What is heard comes thirty times a second: between two there is nothing new to paint.
        if sounding && dt < 0.03 && !f.loom.growing() {
            return;
        }
        f.last = Instant::now();
        let grows = f.loom.growing();
        if f.loom.tick(dt) {
            if grows { cx.mark(self.win) } else { cx.mark_area(self.win, f.loom.thread_area()) }
        }
        let done = !f.loom.settled().is_empty();
        self.face_marks(cx);
        if done && self.ending.as_ref().is_some_and(|e| e.kept) {
            self.ending = None;
            self.relayout(cx);
        }
    }

    /// The thread moves with what is heard; `None`: nothing sounds.
    pub fn face_hears(&mut self, peak: Option<f32>) {
        let Some(f) = &mut self.face else { return };
        match peak {
            Some(p) => f.loom.hear(p),
            None => f.loom.sound.end(),
        }
    }

    /// Where a small widget stands, to paint it again.
    pub fn widget_area(&self, id: &str) -> Option<R> {
        self.face.as_ref()?.loom.area(id)
    }

    /* ── the ending ── */

    /// The ending proposed for the song as it is now.
    fn find_ending(&mut self) {
        let of = (self.version, self.lens.len());
        if self.face.is_none() || self.ending_of == of || self.drag.is_some() {
            return;
        }
        self.ending_of = of;
        let way = self.ending.as_ref().map_or(0, |e| e.way);
        self.ending = self.make_ending(way);
        // Not decided, whatever was before.
        if let Some(f) = &mut self.face {
            f.loom.undecided(1);
        }
    }

    fn make_ending(&self, way: usize) -> Option<Ending> {
        let mut arr = ending::with_ending(&self.arr, way, &self.lens)?;
        edit::name_clips(&mut arr, &mut self.next_uid.clone());
        Some(Ending { arr, first: self.arr.clips.len(), way, kept: false })
    }

    /// The beat the song would end at.
    pub fn ending_end(&self) -> f64 {
        self.ending.as_ref().map_or(0.0, |e| ending::last_beat(&e.arr, &self.lens))
    }

    /// The clips of the ending that is proposed, in the arranger's content.
    pub fn ghosts(&self) -> Vec<(usize, R)> {
        let Some(e) = self.ending.as_ref().filter(|e| !e.kept) else { return Vec::new() };
        let of = |(i, c): (usize, &ArrangementClip)| Some((i, self.clip_place(c, edit::track_of(&self.arr, c)?)));
        e.arr.clips.iter().enumerate().skip(e.first).filter_map(of).collect()
    }

    /// The question of the ending, over its clips.
    fn fog(&self, f: &Face) -> Vec<Fog<Hit>> {
        let Some(e) = &self.ending else { return Vec::new() };
        let v = self.view(V::Arr);
        let m = v.zone_rect(Zone::Main);
        let part = |r: R| {
            let (x, y) = (r.0.max(m.0), r.1.max(m.1));
            let (w, h) = ((r.0 + r.2).min(m.0 + m.2) - x, (r.1 + r.3).min(m.1 + m.3) - y);
            (w > 1.0 && h > 1.0).then_some((x, y, w, h))
        };
        let own = |k: &Kind| match k {
            Kind::Ghost(_) => true,
            Kind::Clip(i) => e.kept && *i as usize >= e.first,
            _ => false,
        };
        let at: Vec<R> = v.items.iter().filter(|i| own(&i.kind)).filter_map(|i| part(v.placed(i))).collect();
        if !v.is_shown() || at.is_empty() {
            return Vec::new();
        }
        let way = |k: &'static str, n: u8| (t(k).to_string(), Hit::Ending(n));
        let (say, ways) = if e.kept {
            (String::new(), vec![way("lite.fog.undo", 3)])
        } else {
            (t("lite.studio.ending.say").to_string(), vec![way("lite.studio.ending.listen", 0), way("lite.fog.keep", 1), way("lite.studio.ending.another", 2)])
        };
        vec![Fog { id: 1, at, ground: f.loom.look.ground(), hue: VIOLET, say, ways, inside: false }]
    }

    fn decide_ending(&mut self, cx: &mut Cx<Self>, n: u8) {
        let Some(e) = &self.ending else { return };
        match n {
            0 if self.is_sounding() => self.stop_all(),
            0 => {
                // From the bar before it.
                let from = (ending::last_beat(&self.arr, &self.lens) - 4.0).max(0.0);
                let arr = e.arr.clone();
                self.settle();
                self.stop_preview();
                self.waiting = Some(Instant::now());
                self.player.play(&arr, from, false);
            }
            1 if !e.kept => {
                let (way, first) = (e.way, e.first);
                self.arr = e.arr.clone();
                self.arr.clips.iter_mut().skip(first).for_each(|c| c.uid = 0);
                self.edited();
                self.ending = Some(Ending { arr: self.arr.clone(), first, way, kept: true });
                self.ending_of = (self.version, self.lens.len());
                if let Some(f) = &mut self.face {
                    f.loom.decided(1, true);
                }
            }
            2 => {
                let way = e.way + 1;
                self.sketches.borrow_mut().clear();
                self.ending = self.make_ending(way);
            }
            _ => {
                if let Some(f) = &mut self.face {
                    f.loom.undecided(1);
                }
                self.undo(cx, true);
            }
        }
        self.relayout(cx);
        cx.mark(self.win);
    }

    /* ── drawing ── */

    pub fn paint_board(&mut self, cv: &mut Canvas) {
        let Some(mut f) = self.face.take() else { return };
        let (title, say) = (self.arr.title.clone(), self.readout.clone());
        let fogs = if f.loom.grown().is_none() { self.fog(&f) } else { Vec::new() };
        f.loom.fogs(fogs);
        f.loom.paint(cv, &mut f.text, &title, &say, |id, pen| match id {
            "song" => self.draw_song(pen),
            "play" => self.draw_play(pen),
            "mix" => self.draw_mix(pen),
            "notes" => self.draw_notes(pen),
            "sound" => self.draw_sound(pen),
            "loops" => self.draw_loops(pen),
            "do" => {
                pen.title(&self.arr.title, &self.status());
                pen.tools(self.board_tools());
            }
            "files" => {
                heading(pen, t("plugin.studio.toolbar.browser"), "", &[]);
                self.draw_views(pen, &[V::Browser]);
            }
            _ => {
                heading(pen, if self.body == Body::WaveMe { "WaveMe" } else { "SynthMe" }, "", &[]);
                self.draw_views(pen, &[V::Head, V::Sounds, V::Build, V::Foot, V::Piano]);
            }
        });
        self.face = Some(f);
        self.paint_over(cv);
    }

    /// The pages as they are, where the layout put them.
    fn draw_views(&self, pen: &mut Pen<Hit>, views: &[V]) {
        pen.window(|cv, _| {
            for v in views.iter().filter(|v| self.view(**v).is_shown()) {
                self.paint_view(cv, *v);
            }
        });
    }

    fn draw_song(&self, pen: &mut Pen<Hit>) {
        let keys = matches!(self.open_widget(), None | Some("song" | "play" | "files"));
        self.draw_views(pen, if keys { &[V::Arr, V::Piano] } else { &[V::Arr] });
    }

    fn draw_play(&self, pen: &mut Pen<Hit>) {
        let on = self.is_sounding();
        let name = t(if on { "plugin.studio.toolbar.stop" } else { "plugin.studio.toolbar.play" });
        let (bars, time) = self.shown.time.split_once(' ').unwrap_or((&self.shown.time, ""));
        let bpm = format!("{} BPM", crate::params::number((self.arr.bpm * 100.0).round() / 100.0));
        pen.title(if self.rec.on.is_some() { t("lite.studio.rec.recording") } else { name }, &bpm);
        pen.number(bars);
        if !pen.big {
            pen.foot(time, 56.0);
            // Recording and the loop are at hand where the widget is wide enough.
            let (r, y) = (17.0, pen.h - pen.pad - 23.0);
            let x = pen.w - pen.pad - 46.0 - 8.0 - r;
            if x - r - pen.pad > 60.0 + r * 2.0 {
                let own = pen.skin;
                let rec = self.rec.on.is_some();
                if !rec {
                    (pen.skin.accent, pen.skin.on) = (own.line, own.ink);
                }
                pen.round_at((x, y), r, Mark::Record, t("lite.studio.rec.record"), Hit::Record);
                pen.skin = own;
            }
            return pen.round(if on { Mark::Stop } else { Mark::Play }, name, Hit::Play);
        }
        let (own, y) = (pen.skin, pen.y);
        pen.text.draw(pen.cv, time, pen.pad, y + 12.0, 17.0, Weight::Regular, own.muted);
        pen.y += 34.0;
        pen.slider(t("plugin.studio.hint.tempo"), &bpm, ((self.arr.bpm - 40.0) / 200.0) as f32, Hit::Field(F::Bpm));
        pen.y += 6.0;
        let rows = [
            (Hit::Record, "lite.studio.rec.record", self.rec.on.is_some()),
            (Hit::CountIn, "lite.studio.rec.countIn", !self.rec.no_count),
            (Hit::Loop, "plugin.studio.toolbar.loop", self.looped),
            (Hit::Metronome, "plugin.studio.toolbar.metronome", self.metronome),
            (Hit::PianoOpen, "lite.studio.rec.keyboard", self.piano.open),
        ];
        for (h, k, on) in rows {
            if pen.y + 34.0 < pen.h - pen.pad - 50.0 {
                pen.choice(t(k), "", on, h);
            }
        }
        pen.foot(&self.name(Hit::Load), 60.0);
        pen.round(if on { Mark::Stop } else { Mark::Play }, name, Hit::Play);
    }

    fn draw_mix(&self, pen: &mut Pen<Hit>) {
        let title = t("plugin.studio.panel.mixer");
        if pen.big {
            let sub = self.measure.as_ref().map_or(String::new(), |m| format!("{:.1} LUFS", m.lufs));
            heading(pen, title, &sub, &[]);
            return self.draw_views(pen, &[V::Detail, V::Insert]);
        }
        let n = self.arr.tracks.len();
        pen.title(title, &if n > 0 { n.to_string() } else { String::new() });
        if n == 0 {
            return pen.words(t("plugin.studio.mixer.empty"), 15.0, 6.0);
        }
        let (top, low) = (pen.y + 6.0, pen.h - pen.pad * 0.8);
        let room = ((pen.inner() + 8.0) / 22.0) as usize;
        let shown = n.min(room.min(MOST).max(1));
        let each = pen.inner() / (shown + 1) as f32;
        let mut bar = |i: usize, p: P, v: f32, name: &str, c: lite_ui::tiny_skia::Color| {
            let x = pen.pad + (i as f32 + 0.5) * each;
            let y = top + (low - top) * (1.0 - fader::place(v));
            fill_rrect(pen.cv, x - 3.0, top, 6.0, low - top, 3.0, pen.skin.line);
            fill_rrect(pen.cv, x - 3.0, y, 6.0, low - y, 3.0, c);
            fill_rrect(pen.cv, x - 8.0, y - 3.0, 16.0, 6.0, 3.0, pen.skin.ink);
            pen.hold((x - each / 2.0, top, each, low - top), name, fader::place(v), Hit::Fader(p));
        };
        for (i, tr) in self.arr.tracks.iter().take(shown).enumerate() {
            let c = track_color(tr.color);
            bar(i, P::Level(i as u8), tr.level, &tr.name, if tr.mute { fade(c, 0.35) } else { c });
        }
        bar(shown, P::Master, self.arr.master, t("plugin.studio.mixer.mainGain"), lite_ui::loom::hex(AMBER));
    }

    fn draw_notes(&self, pen: &mut Pen<Hit>) {
        let title = t("plugin.studio.panel.editor");
        if pen.big {
            heading(pen, title, &self.sel_name(), &[(Hit::PianoOpen, "ui/keyboard", self.name(Hit::PianoOpen), self.piano.open, false)]);
            return self.draw_views(pen, &[V::Strip, V::Detail, V::Piano]);
        }
        pen.title(title, &self.sel_name());
        let r = (pen.pad, pen.y + 4.0, pen.inner(), pen.h - pen.y - 4.0 - pen.pad * 0.8);
        let (Some(p), Some(v)) = (self.pattern(), self.voice()) else {
            if let Some(c) = self.audio_clip() {
                return pen.words(&c.audio.as_ref().map_or(String::new(), |a| a.src.clone()), 15.0, 6.0);
            }
            return pen.words(t("plugin.studio.hint.selectClip"), 15.0, 6.0);
        };
        let steps = (p.steps as f32).max(1.0);
        for i in (0..p.steps).step_by(4).skip(1) {
            fill_rect(pen.cv, r.0 + r.2 * i as f32 / steps, r.1, 1.0, r.3, pen.skin.line);
        }
        if !self.is_roll() {
            // A row for each drum, as in the steps.
            let rows = p.voices.len().max(1) as f32;
            let (tall, each) = ((r.3 / rows).min(16.0), r.2 / steps);
            let from = r.1 + (r.3 - tall * rows) / 2.0;
            for (i, v) in p.voices.iter().enumerate() {
                for n in edit::starts(v, p.steps) {
                    let x = r.0 + n as f32 * each;
                    if x < r.0 + r.2 - 1.0 {
                        fill_rrect(pen.cv, x + 1.0, from + i as f32 * tall + 1.0, (each - 2.0).max(2.0), (tall - 2.0).max(2.0), 2.5, if i == self.voice { pen.skin.accent } else { fade(pen.skin.accent, 0.5) });
                    }
                }
            }
            return;
        }
        let notes = self.roll_notes();
        let (lo, hi) = notes.iter().fold((i32::MAX, i32::MIN), |(a, b), n| (a.min(n.pitch), b.max(n.pitch)));
        let rows = (hi.saturating_sub(lo) + 1).max(6) as f32;
        let tall = (r.3 / rows).min(12.0);
        let from = (r.3 - (hi.saturating_sub(lo) + 1).max(1) as f32 * tall) / 2.0;
        let hits = !edit::is_melodic(&v.kind);
        for n in &notes {
            let x = r.0 + r.2 * n.step / steps;
            if x >= r.0 + r.2 {
                continue;
            }
            let w = if hits { tall.min(8.0) } else { (r.2 * n.length / steps - 1.5).max(3.0) }.min(r.0 + r.2 - x);
            let h = (tall - 1.5).max(2.0);
            fill_rrect(pen.cv, x, r.1 + from + (hi - n.pitch) as f32 * tall, w, h, (h / 2.0).min(3.0), pen.skin.accent);
        }
    }

    /// The name of what is selected.
    fn sel_name(&self) -> String {
        match self.sel {
            Sel::None => String::new(),
            Sel::Arr(i) => self.arr.clips.get(i).map_or(String::new(), |c| clip_name(&self.arr, c)),
            Sel::Lch(t, s) => self.lch.tracks.get(t).map_or(String::new(), |t| format!("{} {}", t.name, s + 1)),
            Sel::Bus(t) => self.arr.tracks.get(t).map_or(String::new(), |t| t.name.clone()),
        }
    }

    /// The knobs that say most of a sound.
    fn best_knobs(&self) -> Vec<P> {
        let Some(v) = self.voice() else { return Vec::new() };
        if v.kind == "drumkit" {
            return vec![P::PadLevel, P::PadPan, P::VLevel];
        }
        let defs: Vec<_> = voices::param_defs_for(&v.kind).iter().filter(|d| d.choices.is_empty()).collect();
        let mut out: Vec<P> = ["cutoff", "attack", "release", "decay", "tone", "tune"].iter().filter_map(|k| defs.iter().find(|d| d.key == *k)).map(|d| P::Synth(d.key)).collect();
        for d in defs {
            if !out.contains(&P::Synth(d.key)) {
                out.push(P::Synth(d.key));
            }
        }
        out.truncate(2);
        out.push(P::VLevel);
        out
    }

    fn draw_sound(&self, pen: &mut Pen<Hit>) {
        let title = t("plugin.studio.panel.devices");
        let who = self.voice().map_or(String::new(), |v| kind_label(&v.kind).to_string());
        if pen.big {
            let v = [(Hit::View(3), "ui/synthme"), (Hit::View(4), "ui/waveme"), (Hit::PianoOpen, "ui/keyboard")];
            heading(pen, title, &who, &v.map(|(h, i)| (h, i, self.name(h), h == Hit::PianoOpen && self.piano.open, false)));
            return self.draw_views(pen, &[V::Strip, V::Detail, V::Piano]);
        }
        pen.title(title, &who);
        let knobs = self.best_knobs();
        if knobs.is_empty() {
            return pen.words(t("plugin.studio.empty.selectClipDevices"), 15.0, 6.0);
        }
        let room = pen.h - pen.y - pen.pad * 0.6;
        let r = ((room - 24.0) / 2.1).clamp(12.0, 30.0);
        let each = pen.inner() / knobs.len() as f32;
        let cy = pen.y + (room - 20.0) / 2.0;
        for (i, p) in knobs.into_iter().enumerate() {
            let s = self.spec(p);
            let d = dial_of(&s, self.value(p));
            let name = pen.text.fit(&s.label, 14.0, Weight::Regular, each - 4.0).to_string();
            pen.knob((pen.pad + (i as f32 + 0.5) * each, cy), r, &name, d.fraction(), Hit::Knob(p));
        }
    }

    fn draw_loops(&self, pen: &mut Pen<Hit>) {
        let title = t("plugin.studio.mixer.launcher");
        let dj = self.page == Page::Dj && self.detail_open;
        if pen.big {
            let both = self.body == Body::Split;
            let v = [
                (Hit::View(if both { 1 } else { 2 }), "ui/layers", t("plugin.studio.toolbar.splitLabel").to_string(), both, false),
                (Hit::Page(3), "ui/speed", t("lite.studio.dj.page").to_string(), dj, false),
                (Hit::PianoOpen, "ui/keyboard", self.name(Hit::PianoOpen), self.piano.open, false),
                (Hit::Play, if self.is_sounding() { "ui/stop" } else { "ui/play" }, self.name(Hit::Play), self.is_sounding(), false),
            ];
            heading(pen, title, "", &v);
            return self.draw_views(pen, &[V::Lch, V::Detail, V::Piano]);
        }
        pen.title(title, "");
        let (rows, cols) = (self.lch.tracks.len().min(4), self.lch.scenes.clamp(1, 6));
        if rows == 0 {
            return;
        }
        let area = (pen.pad, pen.y + 4.0, pen.inner(), pen.h - pen.y - 4.0 - pen.pad * 0.8);
        let (w, h) = (area.2 / cols as f32, area.3 / rows as f32);
        for t in 0..rows {
            let (c, state) = (track_color(self.lch.tracks[t].color), self.shown.launch.get(t));
            for s in 0..cols {
                let r = (area.0 + s as f32 * w + 1.5, area.1 + t as f32 * h + 1.5, w - 3.0, h - 3.0);
                let Some(p) = self.lch.clip(t, s) else {
                    fill_rrect(pen.cv, r.0, r.1, r.2, r.3, 5.0, fade(pen.skin.line, 0.6));
                    continue;
                };
                let plays = state.is_some_and(|l| l.playing == Some(s as u16));
                let waits = state.is_some_and(|l| l.queued == Some(s as u16));
                let on = if plays { c } else { mix(pen.skin.ground, c, if waits { 0.75 } else { 0.5 }) };
                fill_rrect(pen.cv, r.0, r.1, r.2, r.3, 5.0, on);
                if plays && r.3 > 11.0 {
                    icon::draw(pen.cv, "ui/stop", r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 10.0, pen.skin.ground);
                }
                pen.hit(r, &p.title, plays, if plays { Hit::LaunchStop(t as u8) } else { Hit::CellPlay(t as u8, s as u16) });
            }
        }
    }
}

/// A question for the assistant, as from the other apps.
fn ask_chat(q: &str) {
    let msg = format!("ask {q}");
    if !lite_ui::app::send("lite-chat", &msg) {
        if let Ok(mut c) = std::process::Command::new("lite-chat").arg(&msg).spawn() {
            std::thread::spawn(move || c.wait());
        }
    }
}

/// The name of a large widget with its round tools, the last at the edge. Those that can
/// do nothing now are only drawn.
fn heading(p: &mut Pen<Hit>, name: &str, sub: &str, list: &[(Hit, &'static str, String, bool, bool)]) {
    use lite_ui::text::baseline;
    let own = p.skin;
    let mut at = p.w - p.pad - 16.0;
    for (h, name, label, on, off) in list.iter().rev() {
        if *off {
            icon::draw(p.cv, name, at, 27.0, 18.0, fade(own.ink, 0.3));
        } else {
            if !on {
                (p.skin.accent, p.skin.on) = (own.line, own.ink);
            }
            p.round_at((at, 27.0), 16.0, Mark::Icon(name), label, *h);
            p.skin = own;
        }
        at -= 38.0;
    }
    let end = if list.is_empty() { p.w - p.pad } else { at + 10.0 };
    let (x, base) = (p.pad, baseline(p.y, 23.0, 17.0));
    let x = p.text.draw_fit(p.cv, name, x, base, 17.0, Weight::Medium, own.ink, (end - x).max(20.0)) + 12.0;
    if end - x > 40.0 {
        p.text.draw_fit(p.cv, sub, x, base, 15.0, Weight::Regular, own.muted, end - x);
    }
    p.y += 27.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_called_by_what_it_is_about() {
        let mut a = edit::blank("Song");
        edit::add_track(&mut a, "Lead", edit::lead_pattern());
        let l = Launcher::default();
        let was = (a.clone(), l.clone());
        let name = |b: &Arrangement| called(&was, &(b, &l)).name;
        let mut b = a.clone();
        b.bpm = 96.0;
        assert_eq!(name(&b), "96 BPM");
        let mut b = a.clone();
        b.tracks[0].level = 0.3;
        assert_eq!(name(&b), "Lead");
        let mut b = a.clone();
        edit::add_track(&mut b, "Bass", edit::lead_pattern());
        assert_eq!(name(&b), "Bass");
        let mut b = a.clone();
        b.clips[0].pattern.voices[0].synth.insert("cutoff".into(), 300.0);
        assert_eq!(called(&was, &(&b, &l)).hue, PINK);
    }
}
