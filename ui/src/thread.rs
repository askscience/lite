//! The thread: one line of things in time, made of the assistant's dots.
//!
//! The thing in focus is a card, the others one line each; under it the dots swell and
//! take its colour. Whatever changes place moves from where it was seen to where it
//! goes. The program gives the [`Row`]s and the [`Head`]; this module holds the places,
//! the springs, the picture and what is under a point.
//!
//! Costs: at rest only the column of dots is painted, a few times a second; cards are
//! drawn once and then only laid down; rows out of sight cost nothing.

use std::collections::VecDeque;

use std::rc::Rc;

use crate::tiny_skia::{Color, Pixmap, PixmapMut};

use crate::canvas::{fill_rect, fill_rrect, shade_down};
use crate::color::{fade, mix, mix_ok, rgba};
use crate::talk::{self, Talk};
use crate::text::baseline;
use crate::{icon, inside, Canvas, Text, Weight, R};

/// Between two dots.
const PITCH: f32 = 6.9;
const COLUMNS: usize = 9;
/// The first column, and where the text starts.
const DOTS_X: f32 = 18.0;
pub const TEXT_X: f32 = 94.0;
/// One line.
const LINE: f32 = 50.0;
/// A row that a search leaves out.
const DIM: f32 = 6.0;
/// Between what happened, what is live and what comes.
const GAP: f32 = 14.0;
/// Under this the rows fade into the head.
const TOP: f32 = 122.0;
const RADIUS: f32 = 22.0;
/// How long a ripple runs, in seconds.
const RIPPLE: f32 = 1.5;
/// At rest the dots take a step this often, in seconds.
const REST: f32 = 0.066;
const REST_SLOW: f32 = 0.2;

pub fn ground() -> Color {
    rgba(7, 8, 12, 1.0)
}

/// Lite's own light, for what has no colour.
pub fn light() -> Color {
    rgba(122, 169, 255, 1.0)
}

/// What the card of a row holds.
#[derive(Clone, Debug, Default)]
pub enum Body {
    #[default]
    Plain,
    /// One picture, or a few of a group.
    Pictures(Vec<Rc<Pixmap>>),
    /// Buttons, the first one filled.
    Actions(Vec<String>),
    /// A question with its answer, as tall as they need. Without a frame it stands open
    /// also when it is not in focus.
    Talk(Rc<Talk>),
    /// Something to do, on one line, with its key at the right.
    Press(String),
}

/// Which side of now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Past,
    Now,
    Next,
}

#[derive(Clone, Debug)]
pub struct Row {
    /// The same thing keeps its key: it moves instead of appearing.
    pub key: String,
    pub color: Color,
    /// An icon of the library ("apps/notes"), or a picture of its own.
    pub icon: &'static str,
    pub own_icon: Option<Rc<Pixmap>>,
    pub name: String,
    /// Under the name on the card.
    pub note: String,
    /// Beside the name on the line.
    pub time: String,
    /// A small icon before the time (the device it is open on).
    pub mark: &'static str,
    pub side: Side,
    pub body: Body,
    /// How much it holds, 0 to 1: the dots are wider there.
    pub amount: f32,
    /// Not looked at yet: it breathes.
    pub fresh: bool,
    /// Left out by a search: no text, almost no height.
    pub dim: bool,
    /// A place to put something, not a thing.
    pub slot: bool,
}

impl Default for Row {
    fn default() -> Row {
        Row { key: String::new(), color: light(), icon: "", own_icon: None, name: String::new(), note: String::new(), time: String::new(), mark: "", side: Side::Past, body: Body::Plain, amount: 0.0, fresh: false, dim: false, slot: false }
    }
}

impl Row {
    /// The height of its card.
    fn card(&self) -> f32 {
        match &self.body {
            Body::Plain => 128.0,
            Body::Pictures(p) if p.is_empty() => 128.0,
            Body::Pictures(_) => 190.0,
            Body::Actions(_) => 178.0,
            Body::Talk(t) => t.height + 14.0,
            Body::Press(_) => 60.0,
        }
    }

    /// Whole on the thread, in focus or not.
    fn open(&self) -> bool {
        match &self.body {
            Body::Talk(t) => t.is_open(),
            Body::Press(_) => true,
            _ => false,
        }
    }
}

/// The words on top.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Head {
    pub big: String,
    pub small: String,
    /// The big words are being typed: a caret stands after them.
    pub typing: bool,
    /// They only say what can be typed.
    pub hint: bool,
    /// A link after the small words ("Undo").
    pub link: String,
    /// On the right: the way back, or to the subject kept aside.
    pub aside: String,
    /// A word beside the big ones that turns something on, and whether it is.
    pub tab: Option<(String, bool)>,
    /// A subject's own colour, for the caret, the link and a second wave of dots.
    pub color: Option<Color>,
}

/// What is under a point.
#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    Row(String),
    Action(String, usize),
    /// A link in an answer, and the picture under it.
    Web(String),
    Picture(String),
    Head,
    Link,
    Aside,
    Tab,
    Dots,
}

struct Cell {
    row: Row,
    /// How much it is there, how much it is in focus, its height and middle.
    g: f32,
    f: f32,
    h: f32,
    y: f32,
    /// Where it is seen, and how far that is from its place.
    sy: f32,
    off: f32,
    flip: Option<f32>,
    /// No longer given: it fades away.
    gone: bool,
    card: Option<Drawn>,
    /// The height of its card, which grows with what is written on it.
    full: f32,
    /// How far a card taller than the thread was read, and where that goes.
    pan: f32,
    pan_to: f32,
    /// The end of what is being written stays in sight.
    follow: bool,
}

/// A card as it was drawn: its size in device pixels, from which of its rows on.
struct Drawn {
    size: (u32, u32),
    /// In focus: what is to be pressed looks so.
    on: bool,
    from: u32,
    pm: Rc<Pixmap>,
}

struct Ripple {
    key: String,
    color: Color,
    age: f32,
    big: bool,
}

/// How many points of a sound go by in a second (lite-voice sends one every 3.75 ms), and
/// how many of them are in a pixel of the thread.
const POINTS: f32 = 1000.0 / 3.75;
const DENSE: f32 = 0.5;
/// Points kept back, so that one that comes late is not missed.
const SPARE: usize = 16;

/// A sound on the thread, as it is: a question comes in from the ends to the thing in
/// focus, an answer goes out from it.
#[derive(Clone, Debug, Default)]
pub struct Sound {
    /// Heard already, the newest first.
    past: VecDeque<f32>,
    next: VecDeque<f32>,
    flowing: bool,
    owed: f32,
    hers: bool,
    on: bool,
    height: f32,
}

impl Sound {
    /// Some more of it (-127 to 127), of the user's voice or the assistant's.
    pub fn hear(&mut self, points: &[i8], hers: bool) {
        if self.hers != hers {
            *self = Sound { hers, height: self.height, ..Default::default() };
        }
        self.on = true;
        self.next.extend(points.iter().map(|p| f32::from(*p) / 127.0));
        // Never more than a moment behind.
        let late = self.next.len().saturating_sub(120);
        self.next.drain(..late);
    }

    pub fn end(&mut self) {
        self.on = false;
    }

    /// There is something of it to be seen.
    pub fn moving(&self) -> bool {
        self.on || self.height > 0.01
    }

    pub fn hers(&self) -> bool {
        self.hers
    }

    /// How much of the thread is the sound's, 0 to 1.
    pub fn height(&self) -> f32 {
        self.height
    }

    pub fn tick(&mut self, dt: f32) {
        self.height += (f32::from(u8::from(self.on)) - self.height) * step(0.12, dt);
        if !self.moving() {
            *self = Sound { hers: self.hers, ..Default::default() };
            return;
        }
        // A little faster when it is behind.
        self.owed += dt * POINTS * if self.next.len() > SPARE * 3 { 1.2 } else { 1.0 };
        while self.owed >= 1.0 {
            self.owed -= 1.0;
            self.flowing = !self.next.is_empty() && (self.flowing || self.next.len() >= SPARE);
            let p = if self.flowing { self.next.pop_front() } else { None };
            self.past.push_front(p.unwrap_or(0.0));
        }
        self.past.truncate(1200);
    }

    /// How far the sound goes to either side, -1 to 1, on `wide` pixels of the thread
    /// that are `from` pixels away from where it enters.
    pub fn reach(&self, from: f32, wide: f32) -> (f32, f32) {
        let a = (from.max(0.0) * DENSE) as usize;
        let far = (-from.max(0.0) / 900.0).exp() * self.height;
        let (lo, hi) = self.past.iter().skip(a).take((wide * DENSE).ceil() as usize).fold((0.0f32, 0.0f32), |m, p| (m.0.min(*p), m.1.max(*p)));
        (lo * far, hi * far)
    }

    /// Silence: the middle line, still, while somebody may speak.
    pub fn rest(&self, at: f32) -> f32 {
        if at.abs() < 0.5 { 0.45 * self.height } else { 0.0 }
    }

    /// How lit a dot is that stands `at` from the middle line (in dots, up to `half`),
    /// where the sound has that reach.
    pub fn lit(at: f32, half: f32, (lo, hi): (f32, f32)) -> f32 {
        let out = (lo * half - at).max(at - hi * half).max(0.0);
        unit(1.0 - out / 0.9) * unit((hi - lo) * 5.0)
    }
}

/// The state of the thread.
pub struct Thread {
    cells: Vec<Cell>,
    pub size: (f32, f32),
    /// Where the focus stands, and where it goes to for a while (a keyboard on the
    /// screen, places to choose from).
    eye: f32,
    pub eye_to: Option<f32>,
    /// Space at the bottom covered by something.
    pub below: f32,
    at: f32,
    to: f32,
    vel: f32,
    scrolling: bool,
    jolt: f32,
    cam: Option<f32>,
    lv: f32,
    a: f32,
    b: f32,
    /// Listening: the dots move with this voice, 0 to 1.
    pub voice: Option<f32>,
    /// What is heard, on the dots.
    pub sound: Sound,
    /// The rows are one conversation: it begins under the head, and its end stays at the
    /// bottom.
    pub talking: bool,
    /// How far the conversation stands from where the focus would put it, and where the
    /// light on the dots is.
    shift: f32,
    lamp: Option<f32>,
    /// The assistant is at work: the dots are lively, and nothing goes away.
    pub thinking: bool,
    /// The thing being carried, and the place under it.
    pub lifted: Option<String>,
    pub over: Option<String>,
    head: Head,
    head_age: f32,
    calm: f32,
    second: f32,
    second_color: Color,
    ripples: Vec<Ripple>,
    glow: Option<([u8; 4], u32, Pixmap)>,
    rest: f32,
    since: f32,
    blink: f32,
    /// No motion, for who asked for none.
    pub still: bool,
    whole: bool,
}

/// `x` of the way there in one frame of a 60th, for a frame of `dt` seconds.
fn step(k: f32, dt: f32) -> f32 {
    1.0 - (1.0 - k).powf(dt * 60.0)
}

fn unit(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

fn ease(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn between(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Whether a conversation begins now: it is in its place at once.
fn first_talk(lamp: Option<f32>, talking: bool) -> bool {
    talking && lamp.is_none()
}

/// How lit the dot of column `x` is on row `n`: the assistant's wave
/// ([`crate::assistant`]), running down the thread.
fn lit(n: f32, x: usize, lv: f32, a: f32, b: f32) -> f32 {
    let w = (n * 0.42 - a).sin() * 1.7 * lv + (n * 0.19 + b).sin() * 1.1;
    unit(1.0 - (x as f32 - 4.0 - w).abs() / (1.1 + lv * 2.4))
}

impl Default for Thread {
    fn default() -> Thread {
        Thread::new()
    }
}

impl Thread {
    pub fn new() -> Thread {
        Thread {
            cells: Vec::new(),
            size: (0.0, 0.0),
            eye: 330.0,
            eye_to: None,
            below: 0.0,
            at: 0.0,
            to: 0.0,
            vel: 0.0,
            scrolling: false,
            jolt: 0.0,
            cam: None,
            lv: 0.16,
            a: 1.2,
            b: 0.4,
            voice: None,
            sound: Sound::default(),
            talking: false,
            shift: 0.0,
            lamp: None,
            thinking: false,
            lifted: None,
            over: None,
            head: Head::default(),
            head_age: 1.0,
            calm: 0.0,
            second: 0.0,
            second_color: light(),
            ripples: Vec::new(),
            glow: None,
            rest: if crate::machine::is_slow() { REST_SLOW } else { REST },
            since: 0.0,
            blink: 0.0,
            still: false,
            whole: true,
        }
    }

    /// Where the focus stands when nothing asks otherwise.
    fn eye_home(&self) -> f32 {
        // The mockup's 330 of 712 and 372 of 792.
        (self.size.1 * 0.466).round().max(TOP + 60.0)
    }

    pub fn resize(&mut self, w: f32, h: f32) {
        if self.size != (w, h) {
            let first = self.size.0 == 0.0;
            if self.size.0 != w {
                self.cells.iter_mut().for_each(|c| c.card = None);
            }
            self.size = (w, h);
            if first {
                self.eye = self.eye_home();
            }
            self.whole = true;
        }
    }

    /// The theme or the icons changed: nothing drawn before is good.
    pub fn redraw(&mut self) {
        self.cells.iter_mut().for_each(|c| c.card = None);
        self.glow = None;
        self.whole = true;
    }

    fn shown(&self) -> impl Iterator<Item = &Cell> {
        self.cells.iter().filter(|c| !c.gone && !c.row.dim)
    }

    pub fn len(&self) -> usize {
        self.shown().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The row in focus.
    pub fn focus(&self) -> Option<&Row> {
        let i = self.to.round().clamp(0.0, self.len().saturating_sub(1) as f32) as usize;
        self.shown().nth(i).map(|c| &c.row)
    }

    fn place(&self, key: &str) -> Option<usize> {
        self.shown().position(|c| c.row.key == key)
    }

    pub fn row(&self, key: &str) -> Option<&Row> {
        self.cells.iter().find(|c| !c.gone && c.row.key == key).map(|c| &c.row)
    }

    /// Gives the rows, oldest first. The focus goes to `focus`, else stays on the same
    /// thing, else goes to the last one that is not still to come. `from`: new rows come
    /// out of this one (a group that opens).
    pub fn set(&mut self, rows: Vec<Row>, focus: Option<&str>, from: Option<&str>) {
        let kept = focus.map(str::to_string).or_else(|| self.focus().map(|r| r.key.clone()));
        let source = from.and_then(|k| self.cells.iter().find(|c| c.row.key == k)).map(|c| c.sy);
        let first = self.cells.is_empty();
        let mut old: Vec<Option<Cell>> = std::mem::take(&mut self.cells).into_iter().map(Some).collect();
        let keys: Vec<String> = old.iter().flatten().map(|c| c.row.key.clone()).collect();
        let mut new: Vec<Cell> = Vec::with_capacity(rows.len());
        for row in rows {
            let was = keys.iter().position(|k| *k == row.key).and_then(|i| old[i].take());
            new.push(match was {
                Some(mut c) => {
                    c.flip = Some(c.sy);
                    c.gone = false;
                    c.card = None;
                    c.row = row;
                    c
                }
                None => Cell { row, g: if first { 1.0 } else { 0.0 }, f: 0.0, h: 0.0, y: 0.0, sy: source.unwrap_or(0.0), off: 0.0, flip: source, gone: false, card: None, full: 0.0, pan: 0.0, pan_to: 0.0, follow: true },
            });
        }
        // What is no longer given fades where it was: after the row it followed.
        for (i, c) in old.into_iter().enumerate() {
            let Some(mut c) = c.filter(|c| c.g > 0.02) else { continue };
            c.gone = true;
            c.flip = Some(c.sy);
            let at = keys[..i].iter().rev().find_map(|k| new.iter().position(|n| n.row.key == *k)).map_or(0, |p| p + 1);
            new.insert(at, c);
        }
        self.cells = new;
        let last = self.shown().collect::<Vec<_>>().iter().rposition(|c| c.row.side != Side::Next).unwrap_or(0);
        let i = kept.and_then(|k| self.place(&k)).unwrap_or(last) as f32;
        self.at = i;
        self.to = i;
        self.vel = 0.0;
        self.jolt = if first || self.still { 0.0 } else { 1.0 };
        self.whole = true;
    }

    /// Changes one row in its place, without moving anything.
    pub fn change(&mut self, key: &str, f: impl FnOnce(&mut Row)) {
        if let Some(c) = self.cells.iter_mut().find(|c| c.row.key == key) {
            f(&mut c.row);
            c.card = None;
            self.whole = true;
        }
    }

    /// The same thing under another name, where it stands.
    pub fn rename(&mut self, key: &str, to: &str) {
        if let Some(c) = self.cells.iter_mut().find(|c| c.row.key == key) {
            c.row.key = to.into();
        }
    }

    pub fn set_head(&mut self, head: Head) {
        if self.head != head {
            // Letters being typed do not slide in.
            if !(head.typing && self.head.typing) {
                self.head_age = 0.0;
            }
            if let Some(c) = head.color {
                self.second_color = c;
            }
            self.blink = 0.0;
            self.head = head;
            self.whole = true;
        }
    }

    pub fn head(&self) -> &Head {
        &self.head
    }

    pub fn go(&mut self, key: &str) {
        if let Some(i) = self.place(key) {
            self.to = i as f32;
            self.whole = true;
        }
    }

    /// The focus goes where it stands when nothing chose another place.
    pub fn aim(&mut self) {
        let last = self.shown().collect::<Vec<_>>().iter().rposition(|c| c.row.side != Side::Next).unwrap_or(0);
        self.to = last as f32;
        self.whole = true;
    }

    /// The place of the card in focus among the cells.
    fn here(&self) -> Option<usize> {
        let i = self.to.round().max(0.0) as usize;
        self.cells.iter().enumerate().filter(|(_, c)| !c.gone && !c.row.dim).nth(i).map(|(i, _)| i)
    }

    /// How far down a card of `full` stands to begin under the head, and how much of it
    /// is still below the end.
    fn reach(&self, full: f32) -> (f32, f32) {
        let (top, end) = (TOP + 8.0, self.bottom() - 30.0);
        ((full / 2.0 - (self.eye - top)).max(0.0), (full - (end - top)).max(0.0))
    }

    /// Reads on in a card taller than the thread. False when it has no more that way.
    pub fn read(&mut self, dy: f32) -> bool {
        let Some(i) = self.here() else { return false };
        let most = self.reach(self.cells[i].full).1;
        let c = &mut self.cells[i];
        let to = (c.pan_to + dy).clamp(0.0, most);
        if c.f < 0.5 || (to - c.pan_to).abs() < 0.5 {
            return false;
        }
        c.pan_to = to;
        c.follow = to >= most - 1.0;
        self.whole = true;
        true
    }

    /// The rows that are cards now or may be soon.
    pub fn near(&self) -> impl Iterator<Item = &Row> {
        let i = self.to.round().max(0.0) as usize;
        // Of what is open more of it is seen at once.
        let by = if self.shown().any(|c| c.row.open()) { 10 } else { 1 };
        self.shown().skip(i.saturating_sub(by)).take(i.min(by) + by + 1).map(|c| &c.row)
    }

    /// Whether what is in focus waits for the first words of its answer.
    fn waits(&self) -> bool {
        self.here().is_some_and(|i| matches!(&self.cells[i].row.body, Body::Talk(t) if t.dots.is_some() || t.caret.is_some()))
    }

    /// The next (or the one before) comes in focus. True when it changed.
    pub fn step(&mut self, by: i32) -> bool {
        let to = (self.to.round() + by as f32).clamp(0.0, self.len().saturating_sub(1) as f32);
        let changed = to != self.to.round();
        self.to = to;
        if let Some(i) = self.here().filter(|_| changed && by < 0 && self.talking) {
            // Upwards what was said is read from its end.
            let most = self.reach(self.cells[i].full).1;
            (self.cells[i].pan, self.cells[i].pan_to) = (most, most);
        }
        self.whole |= changed;
        changed
    }

    /// A finger or a held button moves the thread by `dy`.
    pub fn drag(&mut self, dy: f32) {
        if self.talking && self.read(-dy) {
            return;
        }
        let o = self.at;
        self.scrolling = true;
        self.at = (self.at - dy / 92.0).clamp(-0.3, (self.len() as f32 - 0.7).max(0.0));
        self.to = self.at;
        self.vel = between(self.vel, self.at - o, 0.5);
        self.whole = true;
    }

    /// It is let go: the thread runs on and stops on a row.
    pub fn release(&mut self) {
        self.scrolling = false;
        self.to = (self.at + self.vel * 6.0).round().clamp(0.0, self.len().saturating_sub(1) as f32);
        self.whole = true;
    }

    /// A wave in the thing's colour runs along the thread.
    pub fn ripple(&mut self, key: &str, big: bool) {
        if let Some(c) = self.cells.iter().find(|c| c.row.key == key).filter(|_| !self.still) {
            self.ripples.push(Ripple { key: key.into(), color: c.row.color, age: 0.0, big });
            self.whole = true;
        }
    }

    /// Whether everything is to be painted again, not only the dots.
    pub fn moving(&self) -> bool {
        self.whole || self.scrolling || self.voice.is_some() || self.sound.moving()
    }

    /// The place (a slot) nearest to `y`, while something is carried.
    pub fn slot_at(&self, y: f32) -> Option<&Row> {
        self.shown().filter(|c| c.row.slot).map(|c| ((c.sy - y).abs(), c)).filter(|(d, _)| *d < 34.0).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, c)| &c.row)
    }

    /// Goes on by `dt` seconds. `Some(area)` when that has to be painted.
    pub fn tick(&mut self, dt: f32) -> Option<R> {
        if self.size.1 < 1.0 {
            // Its window has no size yet.
            return None;
        }
        let dt = dt.min(0.1);
        let (w, h) = self.size;
        if !self.moving() {
            // At rest only the dots move, a few times a second.
            self.since += dt;
            self.blink += dt;
            let fresh = self.cells.iter().any(|c| c.row.fresh);
            if (self.still && !fresh) || self.since < self.pace() {
                return None;
            }
            let dt = std::mem::take(&mut self.since);
            self.wave(dt.min(0.25));
            let caret = self.head.typing || self.waits();
            return Some(if caret { (0.0, 0.0, w, h) } else { (0.0, 0.0, TEXT_X - 6.0, h) });
        }
        self.since = 0.0;
        self.whole = false;
        let mut busy = false;
        self.wave(dt);
        self.blink += dt;
        if self.head_age < 0.3 {
            self.head_age += dt;
            busy = true;
        }
        let soft = between(1.0, 0.15, self.jolt);
        self.jolt = if self.jolt < 0.02 { 0.0 } else { self.jolt * 0.95f32.powf(dt * 60.0) };
        if self.still {
            self.at = self.to;
        } else if !self.scrolling {
            let o = self.at;
            self.at += (self.to - self.at) * step(0.13, dt);
            if (self.to - self.at).abs() < 0.001 {
                self.at = self.to;
            }
            self.vel = between(self.vel, self.at - o, step(0.3, dt));
        } else {
            self.vel *= 0.85f32.powf(dt * 60.0);
        }
        let now = |k: f32| if self.still { 1.0 } else { step(k, dt) };
        let eye = self.eye_to.unwrap_or_else(|| self.eye_home());
        self.eye += (eye - self.eye) * now(0.14);
        let calm = f32::from(u8::from(self.cells.iter().any(|c| c.row.dim)));
        self.calm += (calm - self.calm) * now(0.1);
        let second = f32::from(u8::from(self.head.color.is_some()));
        self.second += (second - self.second) * now(0.07);
        busy |= self.at != self.to || (eye - self.eye).abs() > 0.3 || (calm - self.calm).abs() > 0.01 || (second - self.second).abs() > 0.01 || self.jolt > 0.0;

        // Heights and places.
        let carried = self.lifted.is_some();
        let (reach, still) = ((TOP + 8.0, self.bottom() - 30.0, self.eye), self.still);
        let mut read = 0.0;
        let (at, to, quick, slow) = (self.at, self.to.round(), now(0.3), now(0.13));
        let (mut i, mut y, mut side, mut spots) = (0usize, 0.0f32, None, Vec::new());
        for c in &mut self.cells {
            let on = !c.gone && !c.row.dim;
            let near = if on && !carried { ease(1.0 - unit((i as f32 - at).abs())) } else { 0.0 };
            let there = f32::from(u8::from(on));
            c.g += (there - c.g) * if self.jolt > 0.0 { slow } else { quick };
            c.f += (near - c.f) * soft.max(now(0.0));
            busy |= (there - c.g).abs() > 0.005 || (near - c.f).abs() > 0.005;
            if (there - c.g).abs() <= 0.005 {
                c.g = there;
            }
            let least = if c.gone { 0.0 } else { DIM };
            let card = c.row.card();
            let open = c.row.open();
            if c.full == 0.0 || c.f < 0.05 || still || open || !matches!(c.row.body, Body::Talk(_)) {
                c.full = card;
            } else if c.full != card {
                c.full += (card - c.full) * quick;
                if (card - c.full).abs() < 0.4 { c.full = card } else { busy = true }
            }
            c.h = between(least, between(LINE, c.full, if open { 1.0 } else { c.f }), c.g);
            // A tall card begins under the head and is read from there.
            let (down, most) = ((c.full / 2.0 - (reach.2 - reach.0)).max(0.0), (c.full - (reach.1 - reach.0)).max(0.0));
            if matches!(&c.row.body, Body::Talk(t) if t.grows) && c.follow {
                c.pan_to = most;
            }
            if c.f < 0.05 && !(on && i as f32 == to) {
                (c.pan, c.pan_to, c.follow) = (0.0, 0.0, true);
            }
            c.pan_to = c.pan_to.min(most);
            c.pan += (c.pan_to - c.pan) * now(0.2);
            if (c.pan_to - c.pan).abs() < 0.3 { c.pan = c.pan_to } else { busy = true }
            if on {
                read += (c.pan - down) * c.f;
            }
            if side.is_some_and(|s| s != c.row.side) {
                y += GAP * c.g;
            }
            if on {
                side = Some(c.row.side);
                i += 1;
            }
            c.y = y + c.h / 2.0;
            y += c.h;
            if on {
                spots.push(c.y);
            }
        }
        let cam = match spots.len() {
            0 => 0.0,
            n => {
                let a = self.at.clamp(0.0, (n - 1) as f32);
                let i = a.floor() as usize;
                between(spots[i], spots[(i + 1).min(n - 1)], a.fract()) + (self.at - a) * 60.0
            }
        } + read;
        // A conversation leaves no room above its start nor under its end.
        let shift = match (self.talking, spots.first(), self.cells.iter().find(|c| !c.gone && !c.row.dim)) {
            (true, Some(first), Some(c)) => {
                let (top, end) = (first - c.h / 2.0 - cam + self.eye, y - cam + self.eye);
                if end - top <= reach.1 - reach.0 || top > reach.0 { reach.0 - top } else { (reach.1 - end).max(0.0) }
            }
            _ => 0.0,
        };
        if first_talk(self.lamp, self.talking) {
            self.shift = shift;
        }
        self.shift += (shift - self.shift) * now(0.25);
        if (shift - self.shift).abs() < 0.3 { self.shift = shift } else { busy = true }
        let lamp = self.talking.then(|| (self.eye + self.shift).clamp(reach.0 + 20.0, reach.1 - 14.0));
        self.lamp = match (self.lamp, lamp) {
            (Some(l), Some(to)) if (to - l).abs() > 0.4 => {
                busy = true;
                Some(l + (to - l) * now(0.16))
            }
            _ => lamp,
        };
        let was = self.cam.unwrap_or(cam);
        self.cam = Some(was + (cam - was) * between(1.0, now(0.12), self.jolt));
        let keep = if self.still { 0.0 } else { 0.87f32.powf(dt * 60.0) };
        for c in &mut self.cells {
            c.sy = c.y - cam + self.eye + self.shift;
            if let Some(from) = c.flip.take() {
                c.off = from - c.sy;
            }
            c.off *= keep;
            if c.off.abs() < 0.3 { c.off = 0.0 } else { busy = true }
            c.sy += c.off;
        }
        self.cells.retain(|c| !c.gone || c.g > 0.02);
        self.ripples.iter_mut().for_each(|r| r.age += dt / RIPPLE);
        self.ripples.retain(|r| r.age < 1.0);
        busy |= !self.ripples.is_empty() || self.vel.abs() > 0.002;
        self.whole = busy;
        Some((0.0, 0.0, w, h))
    }

    /// The swells go on.
    fn wave(&mut self, dt: f32) {
        if self.still {
            return;
        }
        self.sound.tick(dt);
        // The sound itself moves the dots; only a level, where that is all there is.
        let to = self.voice.filter(|_| !self.sound.moving()).map_or(if self.thinking { 0.6 } else { 0.16 }, |v| 0.45 + v * 0.7);
        self.lv += (to - self.lv) * step(0.07, dt);
        self.a = (self.a + dt * (1.2 + self.lv * 4.0)) % std::f32::consts::TAU;
        self.b = (self.b + dt * 0.8) % std::f32::consts::TAU;
    }

    /// How often the dots take a step at rest.
    fn pace(&self) -> f32 {
        if self.thinking { self.rest.min(0.05) } else { self.rest }
    }

    /// Seconds to the next step, for the loop's sleep.
    pub fn next(&self) -> Option<f32> {
        if self.moving() {
            Some(0.0)
        } else if self.still && !self.cells.iter().any(|c| c.row.fresh) {
            None
        } else {
            Some((self.pace() - self.since).max(0.001))
        }
    }

    /// The width of a card.
    pub fn card_width(&self) -> f32 {
        (self.size.0 - TEXT_X - 18.0).max(60.0)
    }

    fn bottom(&self) -> f32 {
        self.size.1 - self.below
    }

    /// How much of row `c` shows, by its place and by the rest.
    fn opacity(&self, c: &Cell) -> f32 {
        if c.row.open() {
            // What is open fades only at the edges, a part at a time.
            let (top, end) = (c.sy - c.h / 2.0, c.sy + c.h / 2.0);
            return unit((end - TOP) / 40.0) * unit((self.bottom() - 4.0 - top) / 40.0) * ease(unit(c.g * 1.5 - 0.5)) * if self.voice.is_some() { 0.35 } else { 1.0 };
        }
        // A tall card is there as long as a part of it is.
        let tall = (c.h / 2.0 - 90.0).max(0.0);
        let out = unit((c.sy + tall - TOP) / 46.0) * unit((self.bottom() - 24.0 - c.sy + tall) / 50.0);
        let past = if c.row.side == Side::Past { 0.66 } else { 0.9 };
        let carried = match &self.lifted {
            Some(k) if *k == c.row.key => 0.25,
            Some(_) if !c.row.slot => 0.4,
            _ => 1.0,
        };
        out * ease(unit(c.g * 1.5 - 0.5)) * between(past, 1.0, c.f) * if self.voice.is_some() { 0.35 } else { 1.0 } * carried
    }

    /// Paints the whole thread, or the part the canvas stands for.
    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text) {
        let (w, h) = self.size;
        cv.fill(ground());
        let color = self.head.color.or_else(|| self.focus().map(|r| r.color)).unwrap_or_else(light);
        self.paint_glow(cv, color);
        self.paint_dots(cv);
        if cv.visible(TEXT_X - 5.0, 0.0, w, h) {
            for i in 0..self.cells.len() {
                self.paint_row(cv, text, i);
            }
            if self.cells.iter().any(|c| (c.f > 0.2 && c.h > 200.0 || c.row.open()) && c.sy - c.h / 2.0 < TOP) {
                // What is read goes under the head.
                let edge = TOP - 4.0;
                fill_rect(cv, TEXT_X - 4.0, 0.0, w, edge, ground());
                (0..12).for_each(|i| fill_rect(cv, TEXT_X - 4.0, edge + i as f32, w, 1.0, fade(ground(), 1.0 - (i as f32 + 0.5) / 12.0)));
            }
        }
        self.paint_head(cv, text, color);
    }

    /// The light behind the thing in focus.
    fn paint_glow(&mut self, cv: &mut Canvas, color: Color) {
        let side = (400.0 * cv.scale()) as u32;
        let key = color.to_color_u8();
        let key = [key.red(), key.green(), key.blue(), 0];
        if self.glow.as_ref().is_none_or(|g| g.0 != key || g.1 != side) {
            let Some(mut pm) = Pixmap::new(side, side) else { return };
            let half = side as f32 / 2.0;
            for (i, p) in pm.data_mut().chunks_exact_mut(4).enumerate() {
                let (x, y) = ((i as u32 % side) as f32 + 0.5 - half, (i as u32 / side) as f32 + 0.5 - half);
                let a = (1.0 - (x * x + y * y).sqrt() / half).max(0.0) * 0.13;
                // A step of noise less than one level: a slow fade shows no rings.
                let n = ((i as u32).wrapping_mul(2_654_435_761) >> 24) as f32 / 255.0;
                for (c, v) in p.iter_mut().zip(key) {
                    *c = (f32::from(v) * a + n) as u8;
                }
                p[3] = (255.0 * a + n) as u8;
                let a = p[3];
                p[..3].iter_mut().for_each(|c| *c = (*c).min(a));
            }
            self.glow = Some((key, side, pm));
        }
        if let Some((_, side, pm)) = &self.glow {
            let (x, y) = (cv.dev(DOTS_X + 4.0 * PITCH - 200.0), cv.dev(self.lamp.unwrap_or(self.eye) - 200.0));
            crate::canvas::blend_device(cv, pm.as_ref(), 0, 0, *side, *side, x, y);
        }
    }

    fn paint_dots(&mut self, cv: &mut Canvas) {
        if !cv.visible(DOTS_X - 4.0, 0.0, COLUMNS as f32 * PITCH + 8.0, self.size.1) {
            return;
        }
        let cam = self.cam.unwrap_or(0.0);
        let off = cam.rem_euclid(PITCH);
        let first = (cam / PITCH).floor();
        let bottom = self.bottom();
        let near: Vec<&Cell> = self.cells.iter().filter(|c| c.g > 0.3 && c.sy > 60.0 && c.sy < self.size.1 + 20.0).collect();
        // Past ends under the last live thing, or never when nothing is live or comes.
        let last = self.shown().last().map(|c| c.row.side);
        let now = if last == Some(Side::Past) { f32::MAX } else { self.cells.iter().filter(|c| c.row.side == Side::Now && c.g > 0.5).map(|c| c.sy + c.h / 2.0).fold(f32::MIN, f32::max) };
        let ripples: Vec<(f32, &Ripple)> = self.ripples.iter().filter_map(|r| Some((self.cells.iter().find(|c| c.row.key == r.key)?.sy, r))).collect();
        let quiet = between(1.0, 0.2, self.calm.max(self.second));
        let base = light();
        let hers = self.shown().find(|c| c.f > 0.5).map_or(base, |c| c.row.color);
        let (mut n, mut q) = (0.0f32, TOP - 4.0 - off);
        while q < bottom {
            let edge = unit((q - TOP + 6.0) / 60.0) * unit((bottom - q) / 40.0);
            if edge > 0.0 && cv.visible(DOTS_X - 4.0, q - 4.0, 70.0, 8.0) {
                let e = (-((q - self.lamp.unwrap_or(self.eye)).powi(2)) / 5200.0).exp();
                let own = near.iter().map(|c| ((c.sy - q).abs(), *c)).min_by(|a, b| a.0.total_cmp(&b.0));
                let (mut lv, mut hot, mut wide, mut color) = (unit(self.lv + e * 0.55 + self.vel.abs() * 5.0), 0.0, 0.0f32, base);
                if let Some((d, c)) = own {
                    let amount = c.row.amount;
                    let more = amount * c.g * (-(d * d) / (160.0 + 620.0 * amount)).exp();
                    let pulse = if c.row.fresh { 0.35 + 0.35 * (self.blink * 5.0).sin() } else { 0.0 };
                    let chosen = self.over.as_deref() == Some(c.row.key.as_str());
                    let reach = between(26.0 + amount * 150.0, 900.0, c.f) + pulse * 240.0 + if chosen { 120.0 } else { 0.0 };
                    lv += more * 1.5;
                    hot = (-(d * d) / reach).exp() * c.g;
                    wide = c.f.max(pulse).max(more * 0.9).max(if chosen { 0.5 } else { 0.0 });
                    if hot > 0.3 {
                        color = c.row.color;
                    }
                }
                let (mut run, mut run_color) = (0.0f32, base);
                for (y, r) in &ripples {
                    let z = (q - y).abs() - r.age * if r.big { 640.0 } else { 420.0 };
                    let v = (-(z * z) / 520.0).exp() * (1.0 - r.age) * 1.1;
                    if v > run {
                        (run, run_color) = (v, r.color);
                    }
                }
                // The sound is between the ends and the focus, whoever speaks.
                let eye = self.lamp.unwrap_or(self.eye);
                let end = if q < eye { q - TOP } else { bottom - q };
                let sound = self.sound.reach(if self.sound.hers() { (q - eye).abs() } else { end }, PITCH);
                let calm = 1.0 - 0.8 * self.sound.height();
                let bright = if q < now { 0.9 } else { 0.42 + 0.45 * e.max(hot).max(run).min(1.0) };
                for x in 0..COLUMNS {
                    let warm = hot * (1.0 - (x as f32 - 4.0).abs() / (2.0 + 3.0 * wide));
                    let (mut on, mut c) = ((lit(first + n, x, lv, self.a, self.b) * quiet * calm).max(warm * calm), color);
                    let heard = Sound::lit(x as f32 - 4.0, 4.4, sound).max(self.sound.rest(x as f32 - 4.0));
                    if heard > on {
                        on = heard;
                        c = if self.sound.hers() { hers } else { base };
                    }
                    if self.second > 0.02 {
                        let u = lit(first + n, x, lv * 0.8, 2.4 - self.a * 0.8, self.b + 1.7) * self.second;
                        if u > on {
                            on = u;
                            c = self.second_color;
                        }
                    }
                    if run > on {
                        on = between(on, run, 0.9);
                        c = run_color;
                    }
                    let alpha = (0.1 + on * between(bright, 0.95, heard)).min(1.0) * edge;
                    dot(cv, DOTS_X + x as f32 * PITCH, q, 0.85 + on.min(1.25) * 1.55, c, alpha);
                }
            }
            q += PITCH;
            n += 1.0;
        }
    }

    fn paint_row(&mut self, cv: &mut Canvas, text: &mut Text, i: usize) {
        let alpha = self.opacity(&self.cells[i]);
        let c = &self.cells[i];
        let high = (c.h - 14.0).max(1.0);
        if alpha < 0.01 && c.row.open() {
            self.cells[i].card = None;
            return;
        }
        if alpha < 0.01 || !cv.visible(TEXT_X, c.sy - c.h / 2.0 - 2.0, self.size.0, c.h.max(30.0) + 4.0) {
            return;
        }
        let wide = self.card_width();
        let open = c.row.open();
        let line = if open { 0.0 } else { unit(1.0 - c.f * 2.6) * alpha };
        if line > 0.01 {
            let r = &c.row;
            let chosen = self.over.as_deref() == Some(r.key.as_str());
            let ink = if !r.slot { rgba(245, 246, 250, 1.0) } else if chosen { Color::WHITE } else { rgba(143, 150, 171, 1.0) };
            let y = baseline(c.sy - 15.0, 30.0, 18.0);
            let grey = fade(rgba(150, 156, 174, 1.0), line);
            let time = text.width(&r.time, 14.0, Weight::Regular) + if r.mark.is_empty() { 0.0 } else { 21.0 };
            let room = (wide - if time > 0.0 { time + 12.0 } else { 0.0 }).max(40.0);
            let end = text.draw_fit(cv, &r.name, TEXT_X, y, 18.0, if chosen { Weight::Medium } else { Weight::Regular }, fade(ink, line), room);
            let mut x = end + 12.0;
            if !r.mark.is_empty() {
                icon::draw(cv, r.mark, x + 7.5, y - 5.0, 15.0, grey);
                x += 21.0;
            }
            text.draw(cv, &r.time, x, y, 14.0, Weight::Regular, grey);
        }
        let card = if open { alpha } else { unit(c.f * 2.2 - 0.55) * alpha };
        if card > 0.01 {
            let whole = c.row.card() - 14.0;
            let (scale, sy) = (cv.scale(), c.sy);
            let (dw, dh) = (cv.dev(wide) as u32, cv.dev(whole) as u32);
            // An answer grows and shrinks at its end, the others around their middle.
            let talk = matches!(c.row.body, Body::Talk(_));
            let top = cv.dev(if talk { sy - c.h / 2.0 + 7.0 } else { sy - whole / 2.0 });
            let cut = cv.dev(((whole - high) / 2.0).max(0.0));
            let cuts = if talk { (0, (dh as i32 - cv.dev(high)).max(0)) } else { (cut, cut) };
            // Of a very long one only the part that shows is drawn, with some to spare.
            let screen = cv.dev(self.size.1).max(1) as u32;
            let (from, rows) = if dh > screen * 2 { (((-top).max(0) as u32 / screen * screen).min(dh - 1), screen * 2) } else { (0, dh) };
            let rows = rows.min(dh - from);
            let on = c.f > 0.5;
            let press = matches!(c.row.body, Body::Press(_));
            if c.card.as_ref().is_none_or(|k| k.size != (dw, dh) || k.from != from || press && k.on != on) {
                let made = draw_card(&self.cells[i].row, on, wide, whole, (dw, rows), from, scale, text);
                self.cells[i].card = made.map(|pm| Drawn { size: (dw, dh), on, from, pm: Rc::new(pm) });
            }
            let c = &self.cells[i];
            if let Some(d) = &c.card {
                lay(cv, &d.pm, (cv.dev(TEXT_X), top), dh as i32, d.from as i32, cuts, if open { 0.0 } else { RADIUS * scale }, card);
            }
            if let (Body::Talk(t), true) = (&c.row.body, open || c.f > 0.6) {
                if let Some((x, y)) = t.caret {
                    let y0 = top as f32 / scale + y;
                    crate::access::add(cv, (TEXT_X, y0 - 11.0, wide, 40.0), || crate::access::Info { role: Some(crate::access::Role::Field), on: true, name: c.row.name.clone(), ..Default::default() });
                    if self.still || self.blink % 1.1 < 0.6 {
                        fill_rrect(cv, TEXT_X + x, y0, 2.0, 18.0, 1.0, light());
                    }
                }
                if let Some((x, y)) = t.dots {
                    let y0 = top as f32 / scale + y;
                    for n in 0..3 {
                        let on = if self.still { 0.7 } else { 0.3 + 0.6 * (0.5 + 0.5 * (self.blink * 5.0 - n as f32 * 0.9).sin()) };
                        dot(cv, TEXT_X + x + n as f32 * 13.0, y0, 3.4, c.row.color, on * card);
                    }
                }
            }
        }
    }

    fn paint_head(&mut self, cv: &mut Canvas, text: &mut Text, color: Color) {
        let h = &self.head;
        if h.big.is_empty() && h.small.is_empty() && !h.typing || !cv.visible(0.0, 40.0, self.size.0, 90.0) {
            return;
        }
        let t = if self.still || h.typing { 1.0 } else { unit(self.head_age / 0.3) };
        let t = 1.0 - (1.0 - t).powi(3);
        let y = 46.0 + (1.0 - t) * 10.0;
        let long = h.big.chars().count() > 17;
        let size = if long { 23.0 } else { 34.0 };
        let ink = if h.hint { rgba(125, 130, 148, 1.0) } else { rgba(245, 246, 250, 1.0) };
        let room = self.size.0 - 48.0 - h.tab.as_ref().map_or(0.0, |t| text.width(&t.0, 15.0, Weight::Medium) + 24.0);
        let base = baseline(y, 38.0, size);
        // Long words lose their start while they are typed, their end otherwise.
        let mut big = h.big.as_str();
        while h.typing && !h.hint && text.width(big, size, Weight::Medium) > room {
            let Some((i, _)) = big.char_indices().nth(1) else { break };
            big = &big[i..];
        }
        let end = text.draw_fit(cv, big, 24.0, base, size, Weight::Medium, fade(ink, t), room);
        if h.typing {
            let name = h.small.clone();
            crate::access::add(cv, (14.0, 40.0, self.size.0 - 28.0, TOP - 50.0), || crate::access::Info { role: Some(crate::access::Role::Field), on: true, name, ..Default::default() });
        }
        if h.typing && (self.still || self.blink % 1.1 < 0.6) {
            let x = if h.hint { 22.0 } else { end + 3.0 };
            fill_rrect(cv, x, base - size * 0.78, 2.5, size * 0.92, 1.25, color);
        }
        let low = baseline(y + 39.0, 21.0, 15.0);
        let small = text.draw_fit(cv, &h.small, 24.0, low, 15.0, Weight::Regular, fade(rgba(169, 174, 191, 1.0), t), room - self.link_width(text));
        if !h.link.is_empty() {
            text.draw(cv, &h.link, small + 10.0, low, 15.0, Weight::Medium, fade(color, t));
        }
        if let Some((name, on)) = &h.tab {
            let r = self.tab_area(name, text);
            if *on {
                fill_rrect(cv, r.0, r.1, r.2, r.3, 16.0, rgba(37, 48, 74, 1.0));
            }
            text.draw(cv, name, r.0 + 12.0, baseline(r.1, r.3, 15.0), 15.0, Weight::Medium, if *on { rgba(219, 230, 255, 1.0) } else { light() });
            crate::access::add(cv, r, || crate::access::Info { on: *on, name: name.clone(), ..Default::default() });
        }
        if !h.aside.is_empty() {
            text.draw_right(cv, &h.aside, self.size.0 - 22.0, baseline(TOP - 20.0, 21.0, 15.0), 15.0, Weight::Medium, light());
        }
    }

    fn tab_area(&self, name: &str, text: &Text) -> R {
        let w = text.width(name, 15.0, Weight::Medium) + 24.0;
        (self.size.0 - 10.0 - w, 49.0, w, 32.0)
    }

    fn link_width(&self, text: &Text) -> f32 {
        if self.head.link.is_empty() { 0.0 } else { text.width(&self.head.link, 15.0, Weight::Medium) + 14.0 }
    }

    /// What is under (`x`, `y`).
    pub fn hit(&self, x: f32, y: f32, text: &Text) -> Option<Hit> {
        let h = &self.head;
        if !h.aside.is_empty() && inside((self.size.0 - 36.0 - text.width(&h.aside, 15.0, Weight::Medium), TOP - 26.0, self.size.0, 34.0), x, y) {
            return Some(Hit::Aside);
        }
        if h.tab.as_ref().is_some_and(|t| inside(self.tab_area(&t.0, text), x, y)) {
            return Some(Hit::Tab);
        }
        if (40.0..TOP - 10.0).contains(&y) {
            let small = text.width(&h.small, 15.0, Weight::Regular).min(self.size.0 - 48.0 - self.link_width(text));
            if !h.link.is_empty() && y > 80.0 && x > 24.0 + small && x < 24.0 + small + self.link_width(text) + 10.0 {
                return Some(Hit::Link);
            }
            return Some(Hit::Head);
        }
        if y < TOP || y > self.bottom() {
            return None;
        }
        if x < TEXT_X - 8.0 {
            return Some(Hit::Dots);
        }
        let c = self.shown().find(|c| c.g > 0.5 && (c.sy - y).abs() <= c.h / 2.0)?;
        if let (Body::Actions(names), true) = (&c.row.body, c.f > 0.6) {
            let whole = c.row.card() - 14.0;
            for (i, r) in actions(names, whole, text).into_iter().enumerate() {
                if inside((r.0 + TEXT_X, r.1 + c.sy - whole / 2.0 - 4.0, r.2, r.3 + 8.0), x, y) {
                    return Some(Hit::Action(c.row.key.clone(), i));
                }
            }
        }
        if let (Body::Talk(t), true) = (&c.row.body, c.row.open() || c.f > 0.6) {
            match t.hit(x - TEXT_X, y - (c.sy - c.h / 2.0 + 7.0)) {
                Some(talk::Hit::Button(i)) => return Some(Hit::Action(c.row.key.clone(), i)),
                Some(talk::Hit::Link(l)) => return Some(Hit::Web(l)),
                Some(talk::Hit::Picture) => return Some(Hit::Picture(c.row.key.clone())),
                None => {}
            }
        }
        Some(Hit::Row(c.row.key.clone()))
    }

    /// Whether the row is open as a card now.
    pub fn is_card(&self, key: &str) -> bool {
        self.cells.iter().any(|c| c.row.key == key && c.f > 0.6)
    }

    /// Where the row in focus is seen, for a window that grows out of it.
    pub fn card_area(&self, key: &str) -> Option<R> {
        let c = self.cells.iter().find(|c| c.row.key == key && !c.gone)?;
        Some((TEXT_X, c.sy - c.h / 2.0 + 7.0, self.card_width(), c.h - 14.0))
    }
}

/// The buttons of a card, from its corner.
fn actions(names: &[String], high: f32, text: &Text) -> Vec<R> {
    let mut x = 16.0;
    names
        .iter()
        .map(|n| {
            let w = text.width(n, 14.5, Weight::Medium) + 28.0;
            let r = (x, high - 15.0 - 36.0, w, 36.0);
            x += w + 8.0;
            r
        })
        .collect()
}

/// A card on its own, laid down later as it is.
#[allow(clippy::too_many_arguments)]
fn draw_card(r: &Row, on: bool, w: f32, h: f32, px: (u32, u32), from: u32, scale: f32, text: &mut Text) -> Option<Pixmap> {
    let mut pm = Pixmap::new(px.0.max(1), px.1.max(1))?;
    let dark = rgba(16, 18, 25, 1.0);
    let ground = mix_ok(dark, r.color, 0.15);
    if let Body::Talk(t) = &r.body {
        t.paint(&mut Canvas::scaled(pm.as_mut(), 0, from, w.ceil() as u32, h.ceil() as u32, scale), text, r.color);
        return Some(pm);
    }
    if let Body::Press(key) = &r.body {
        let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, w.ceil() as u32, h.ceil() as u32, scale);
        let (back, ink) = if on { (rgba(45, 89, 184, 1.0), Color::WHITE) } else { (rgba(18, 24, 38, 1.0), rgba(201, 216, 255, 1.0)) };
        fill_rrect(&mut cv, 0.0, 0.0, w, h, 20.0, back);
        icon::draw(&mut cv, r.icon, 25.0, h / 2.0, 20.0, ink);
        let end = text.width(key, 14.0, Weight::Regular) + 16.0;
        text.draw_right(&mut cv, key, w - 16.0, baseline(0.0, h, 14.0), 14.0, Weight::Regular, fade(ink, 0.8));
        text.draw_fit(&mut cv, &r.name, 45.0, baseline(0.0, h, 17.0), 17.0, Weight::Regular, ink, w - 45.0 - end - 12.0);
        drop(cv);
        return Some(pm);
    }
    pm.fill(ground);
    let mut pictures = false;
    if let Body::Pictures(p) = &r.body {
        pictures = !p.is_empty();
        let places: Vec<R> = match p.len() {
            0 => vec![],
            1 | 2 => vec![(0.0, 0.0, w, h)],
            // One large and two small ones.
            _ => {
                let (a, half) = ((w - 3.0) * 2.0 / 3.0, (h - 3.0) / 2.0);
                vec![(0.0, 0.0, a, h), (a + 3.0, 0.0, w - a - 3.0, half), (a + 3.0, half + 3.0, w - a - 3.0, h - half - 3.0)]
            }
        };
        for (p, r) in p.iter().zip(places) {
            cover(&mut pm.as_mut(), p, (r.0 * scale, r.1 * scale, r.2 * scale, r.3 * scale));
        }
    }
    let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, w.ceil() as u32, h.ceil() as u32, scale);
    if pictures {
        shade_down(&mut cv, (0.0, 0.0, w, h), 0.0, 0.35, rgba(5, 6, 10, 1.0), 0.86, 1.0);
    }
    let tone = if pictures { Color::WHITE } else { r.color };
    match &r.own_icon {
        Some(i) => crate::canvas::blend_device(&mut cv, i.as_ref().as_ref(), 0, 0, i.width(), i.height(), (14.0 * scale) as i32, (14.0 * scale) as i32),
        None if !r.icon.is_empty() => {
            icon::draw(&mut cv, r.icon, 27.0, 27.0, 26.0, tone);
        }
        None => {}
    }
    let mut low = h - 15.0;
    if let Body::Actions(names) = &r.body {
        for (i, (n, a)) in names.iter().zip(actions(names, h, text)).enumerate() {
            let (back, ink) = if i == 0 { (r.color, rgba(11, 12, 16, 1.0)) } else { (mix(rgba(22, 25, 34, 1.0), r.color, 0.26), rgba(245, 246, 250, 1.0)) };
            fill_rrect(&mut cv, a.0, a.1, a.2, a.3, 16.0, back);
            text.draw(&mut cv, n, a.0 + 14.0, baseline(a.1, a.3, 14.5), 14.5, Weight::Medium, ink);
        }
        low -= 48.0;
    }
    let grey = rgba(192, 196, 210, 1.0);
    let room = w - 32.0;
    let note = if r.note.is_empty() { &r.time } else { &r.note };
    if !note.is_empty() {
        let mut x = 16.0;
        if !r.mark.is_empty() {
            icon::draw(&mut cv, r.mark, x + 7.5, low - 9.5, 15.0, grey);
            x += 21.0;
        }
        text.draw_fit(&mut cv, note, x, baseline(low - 20.0, 20.0, 14.0), 14.0, Weight::Regular, grey, room - x + 16.0);
        low -= 23.0;
    }
    let mut lines = Vec::new();
    text.wrap(&r.name, 19.0, Weight::Medium, room, &mut lines);
    // Buttons take the place of the second line.
    lines.truncate(if matches!(r.body, Body::Actions(_)) { 1 } else { 2 });
    let n = lines.len();
    for (i, (a, b)) in lines.iter().enumerate() {
        let y = low - (n - i) as f32 * 23.0;
        // The second line takes all that is left, cut where it no longer fits.
        let part = if i + 1 == n { &r.name[*a..] } else { &r.name[*a..*b] };
        text.draw_fit(&mut cv, part.trim(), 16.0, baseline(y, 23.0, 19.0), 19.0, Weight::Medium, rgba(245, 246, 250, 1.0), room);
    }
    drop(cv);
    Some(pm)
}

/// `src` filling `r` (device pixels), its middle kept.
fn cover(to: &mut PixmapMut, src: &Pixmap, r: R) {
    use crate::tiny_skia::{FilterQuality, Paint, Pattern, Rect, SpreadMode, Transform};
    let (sw, sh) = (src.width() as f32, src.height() as f32);
    let k = (r.2 / sw).max(r.3 / sh);
    let t = Transform::from_translate(r.0 - (sw * k - r.2) / 2.0, r.1 - (sh * k - r.3) / 2.0).pre_scale(k, k);
    let shader = Pattern::new(src.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, 1.0, t);
    if let Some(rect) = Rect::from_xywh(r.0.round(), r.1.round(), r.2.ceil(), r.3.ceil()) {
        to.fill_rect(rect, &Paint { shader, anti_alias: false, ..Paint::default() }, Transform::identity(), None);
    }
}

/// How much of a pixel at `d` from the edge is covered.
fn edge(d: f32) -> f32 {
    unit(d + 0.5)
}

/// Lays a card `h` tall at `at` in device pixels, `cut` rows less above and below,
/// with round corners and `alpha`. `pm` holds its rows from `from` on.
#[allow(clippy::too_many_arguments)]
fn lay(cv: &mut Canvas, pm: &Pixmap, at: (i32, i32), h: i32, from: i32, cut: (i32, i32), radius: f32, alpha: f32) {
    let (x, y) = at;
    let (ox, oy) = cv.origin();
    let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let w = pm.width() as i32;
    let (top, high) = (cut.0, h - cut.0 - cut.1);
    let r = radius.min(high as f32 / 2.0);
    let stride = rw as usize * 4;
    let src = pm.data();
    let data = cv.data_mut();
    for j in top.max(oy - y).max(from)..(top + high).min(rh + oy - y).min(from + pm.height() as i32) {
        let v = (j - top) as f32 + 0.5;
        let dy = (r - v).max(r - (high as f32 - v)).max(0.0);
        for i in 0.max(ox - x)..w.min(rw + ox - x) {
            let u = i as f32 + 0.5;
            let dx = (r - u).max(r - (w as f32 - u)).max(0.0);
            let mut a = alpha;
            if dx > 0.0 && dy > 0.0 {
                a *= edge(r - (dx * dx + dy * dy).sqrt());
            }
            let k = (a * 256.0) as u32;
            if k == 0 {
                continue;
            }
            let s = ((j - from) as usize * w as usize + i as usize) * 4;
            let d = (y + j - oy) as usize * stride + (x + i - ox) as usize * 4;
            // Between the bubbles there is nothing.
            let left = 256 - k * u32::from(src[s + 3]) / 255;
            for c in 0..4 {
                data[d + c] = ((u32::from(src[s + c]) * k + u32::from(data[d + c]) * left) >> 8) as u8;
            }
        }
    }
}

/// One dot, straight on the pixels: there are hundreds in a frame.
pub fn dot(cv: &mut Canvas, x: f32, y: f32, r: f32, color: Color, alpha: f32) {
    let s = cv.scale();
    let (ox, oy) = cv.origin();
    let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let (cx, cy, r) = (x * s - ox as f32, y * s - oy as f32, r * s);
    let rgb = [color.red() * 255.0, color.green() * 255.0, color.blue() * 255.0];
    let (x0, x1) = (((cx - r - 1.0) as i32).max(0), ((cx + r + 2.0) as i32).min(rw));
    let (y0, y1) = (((cy - r - 1.0) as i32).max(0), ((cy + r + 2.0) as i32).min(rh));
    let data = cv.data_mut();
    for j in y0..y1 {
        for i in x0..x1 {
            let (dx, dy) = (i as f32 + 0.5 - cx, j as f32 + 0.5 - cy);
            let a = edge(r - (dx * dx + dy * dy).sqrt()) * alpha;
            if a > 0.0 {
                let p = (j * rw + i) as usize * 4;
                for (d, c) in data[p..p + 3].iter_mut().zip(rgb) {
                    *d = (f32::from(*d) + (c - f32::from(*d)) * a) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(keys: &[(&str, Side)]) -> Vec<Row> {
        keys.iter().map(|(k, s)| Row { key: (*k).into(), name: (*k).into(), side: *s, ..Default::default() }).collect()
    }

    fn thread() -> Thread {
        let mut t = Thread::new();
        t.resize(470.0, 712.0);
        t.set(rows(&[("a", Side::Past), ("b", Side::Past), ("now", Side::Now), ("c", Side::Next)]), None, None);
        t
    }

    fn settle(t: &mut Thread) -> usize {
        (0..600).take_while(|_| t.tick(1.0 / 60.0).is_some() && t.moving()).count()
    }

    #[test]
    fn the_dots_are_the_sound() {
        let mut s = Sound::default();
        s.tick(0.1);
        assert!(!s.moving());
        // A tall moment, then silence.
        s.hear(&[127, -127, 127, -127, 127, -127, 127, -127], true);
        s.hear(&[0; 32], true);
        (0..6).for_each(|_| s.tick(1.0 / 60.0));
        let near = |s: &Sound| (0..100).map(|i| s.reach(i as f32 * 7.0, 7.0).1).fold((0, 0.0, 0), |m, v| if v > m.1 { (m.2, v, m.2 + 1) } else { (m.0, m.1, m.2 + 1) }).0;
        let a = near(&s);
        s.hear(&[0; 32], true);
        (0..6).for_each(|_| s.tick(1.0 / 60.0));
        assert!(near(&s) > a, "it goes on along the thread");
        assert!(Sound::lit(3.0, 4.4, (-0.1, 0.9)) > 0.9 && Sound::lit(-3.0, 4.4, (-0.1, 0.9)) == 0.0);
        assert_eq!(Sound::lit(0.0, 4.4, (0.0, 0.0)), 0.0);
        s.end();
        (0..90).for_each(|_| s.tick(1.0 / 60.0));
        assert!(!s.moving());
    }

    #[test]
    fn starts_on_now_and_comes_to_rest() {
        let mut t = thread();
        assert_eq!(t.focus().unwrap().key, "now");
        assert!(settle(&mut t) < 500);
        assert!(!t.moving());
        assert!((t.card_area("now").unwrap().1 + 57.0 - t.eye).abs() < 1.0);
        // At rest: only the dots, and not at every frame.
        let painted: Vec<R> = (0..60).filter_map(|_| t.tick(1.0 / 60.0)).collect();
        assert!(!painted.is_empty() && painted.len() < 20, "{}", painted.len());
        assert!(painted.iter().all(|r| r.2 < TEXT_X));
    }

    #[test]
    fn keeps_the_thing_in_focus() {
        let mut t = thread();
        t.go("b");
        t.set(rows(&[("x", Side::Past), ("a", Side::Past), ("b", Side::Past), ("now", Side::Now)]), None, None);
        assert_eq!(t.focus().unwrap().key, "b");
        t.set(rows(&[("x", Side::Past), ("now", Side::Now), ("n", Side::Next)]), None, None);
        assert_eq!(t.focus().unwrap().key, "now");
        settle(&mut t);
        assert_eq!(t.cells.len(), 3);
        assert!(t.step(1) && !t.step(1));
        assert_eq!(t.focus().unwrap().key, "n");
    }

    #[test]
    fn nothing_jumps() {
        let mut t = thread();
        settle(&mut t);
        let was = t.card_area("a").unwrap().1;
        let mut r = rows(&[("n1", Side::Past), ("n2", Side::Past), ("a", Side::Past), ("b", Side::Past), ("now", Side::Now)]);
        r[2].side = Side::Now;
        t.set(r, Some("now"), None);
        t.tick(1.0 / 60.0);
        assert!((t.card_area("a").unwrap().1 - was).abs() < 30.0);
    }

    #[test]
    fn a_search_leaves_the_others_dim() {
        let mut t = thread();
        let mut r = rows(&[("a", Side::Past), ("b", Side::Past), ("now", Side::Now), ("c", Side::Next)]);
        r[1].dim = true;
        r[2].dim = true;
        t.set(r, None, None);
        settle(&mut t);
        assert_eq!(t.len(), 2);
        assert_eq!(t.focus().unwrap().key, "a");
        let b = t.cells.iter().find(|c| c.row.key == "b").unwrap();
        assert!((b.h - DIM).abs() < 0.5);
    }

    #[test]
    fn a_part_is_the_same_as_the_whole() {
        let mut text = Text::new();
        let mut t = thread();
        settle(&mut t);
        let mut whole = Pixmap::new(470, 712).unwrap();
        t.paint(&mut Canvas::new(whole.as_mut(), 0, 0, 470, 712), &mut text);
        let mut part = Pixmap::new(88, 712).unwrap();
        t.paint(&mut Canvas::new(part.as_mut(), 0, 0, 470, 712), &mut text);
        for y in 0..712u32 {
            for x in 0..88u32 {
                assert_eq!(whole.pixel(x, y), part.pixel(x, y), "{x} {y}");
            }
        }
        assert!(whole.pixels().iter().any(|p| p.blue() > 150));
    }

    fn long(lines: usize) -> Rc<Talk> {
        let answer = "One more line of the answer.\n\n".repeat(lines);
        Rc::new(Talk::new(&talk::Parts { title: "A chat", ask: "And then?", answer: &answer, buttons: &["Allow".into()], ..Default::default() }, 358.0, &Text::new()))
    }

    #[test]
    fn a_long_answer_is_read_before_the_next_thing() {
        let mut t = thread();
        t.change("b", |r| r.body = Body::Talk(long(80)));
        t.go("b");
        settle(&mut t);
        // It begins under the head, and its end comes to the bottom.
        let top = |t: &Thread| t.card_area("b").unwrap().1;
        assert!((top(&t) - TOP - 15.0).abs() < 2.0, "{}", top(&t));
        assert!(t.read(100.0));
        settle(&mut t);
        assert!((top(&t) - TOP + 85.0).abs() < 2.0, "{}", top(&t));
        while t.read(400.0) {}
        settle(&mut t);
        let (area, text) = (t.card_area("b").unwrap(), Text::new());
        assert!(area.1 + area.3 < 712.0);
        assert_eq!(t.hit(TEXT_X + 30.0, area.1 + area.3 - 25.0, &text), Some(Hit::Action("b".into(), 0)));
        // A part drawn on its own is the same.
        let mut text = Text::new();
        let mut whole = Pixmap::new(470, 712).unwrap();
        t.paint(&mut Canvas::new(whole.as_mut(), 0, 0, 470, 712), &mut text);
        t.redraw();
        let mut part = Pixmap::new(470, 200).unwrap();
        t.paint(&mut Canvas::new(part.as_mut(), 0, 300, 470, 712), &mut text);
        assert!((0..200u32).all(|y| (100..460u32).all(|x| whole.pixel(x, y + 300) == part.pixel(x, y))));
        assert!(!t.read(50.0) && t.step(1));
        settle(&mut t);
        assert!((t.card_area("now").unwrap().1 + 57.0 - t.eye).abs() < 1.0);
    }

    #[test]
    fn what_is_being_written_stays_in_sight() {
        let mut t = thread();
        let grow = |n| Rc::new(Talk::new(&talk::Parts { title: "A chat", ask: "And then?", answer: &"More of it.\n\n".repeat(n), grows: true, ..Default::default() }, 358.0, &Text::new()));
        t.go("b");
        for n in 1..60 {
            t.change("b", |r| r.body = Body::Talk(grow(n)));
            t.tick(1.0 / 60.0);
        }
        settle(&mut t);
        let a = t.card_area("b").unwrap();
        assert!(a.1 < 0.0 && a.1 + a.3 < 712.0 && a.1 + a.3 > 600.0, "{a:?}");
    }

    fn conversation(n: usize) -> Vec<Row> {
        let talk = |ask: &str| Rc::new(Talk::new(&talk::Parts { ask, answer: "Yes, of course.", ..Default::default() }, 358.0, &Text::new()));
        (0..n).map(|i| Row { key: format!("q{i}"), side: Side::Now, body: Body::Talk(talk(&format!("Question {i}"))), ..Default::default() }).collect()
    }

    #[test]
    fn a_conversation_begins_at_the_top_and_ends_at_the_bottom() {
        let mut t = thread();
        t.talking = true;
        t.set(conversation(2), Some("q1"), None);
        settle(&mut t);
        let area = |t: &Thread, k: &str| t.card_area(k).unwrap();
        // Two questions: both whole under the head, though the second is in focus.
        assert!((area(&t, "q0").1 - TOP - 15.0).abs() < 1.5, "{:?}", area(&t, "q0"));
        assert!(area(&t, "q1").1 > area(&t, "q0").1 + area(&t, "q0").3);
        t.set(conversation(20), Some("q19"), None);
        settle(&mut t);
        let last = area(&t, "q19");
        assert!((last.1 + last.3 - (712.0 - 37.0)).abs() < 1.5, "{last:?}");
        assert!(t.near().count() > 8);
        // The first one again.
        while t.step(-1) {}
        settle(&mut t);
        assert!((area(&t, "q0").1 - TOP - 15.0).abs() < 1.5);
        t.talking = false;
        t.set(rows(&[("now", Side::Now)]), None, None);
        settle(&mut t);
        assert!((t.card_area("now").unwrap().1 + 57.0 - t.eye).abs() < 1.0);
    }

    #[test]
    fn a_thread_without_a_size_waits() {
        let mut t = Thread::new();
        t.talking = true;
        assert!(t.tick(0.016).is_none());
    }

    #[test]
    fn finds_what_is_under_the_pointer() {
        let text = Text::new();
        let mut t = thread();
        settle(&mut t);
        assert_eq!(t.hit(200.0, t.eye, &text), Some(Hit::Row("now".into())));
        assert_eq!(t.hit(40.0, t.eye, &text), Some(Hit::Dots));
        assert_eq!(t.hit(100.0, 60.0, &text), Some(Hit::Head));
        assert_eq!(t.hit(200.0, 700.0, &text), None);
    }
}
