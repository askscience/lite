//! The first screen, where no window is open: the hour in dots of light on the water, and
//! under it the thread. A touch, and it goes to its corner while the things of this part of
//! the day come out of the thread; a thing that is looked at becomes a place as large as the
//! screen. The assistant answers in the same light, and what the computer has to say rises
//! out of the thread and goes back into it.
//!
//! The measures are those of a screen of 1140 by 790. [`crate::day`] says what there is.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use lite_thread_core::board::Place;
use lite_thread_core::lay::{lay, Wish};
use lite_thread_core::{Moment, Open};
use lite_ui::app::{Id, BTN_LEFT, BTN_RIGHT};
use lite_ui::canvas::{fill_circle, fill_rect, fill_ring, round_corners, shade_down};
use lite_ui::color::{fade, mix_ok, oklch, to_oklch};
use lite_ui::gpu::{self, List, Paper};
use lite_ui::i18n::t;
use lite_ui::sprites::{Picture, Sprite, Stage};
use lite_ui::scene::{self, Field, Scene, Sight, Small, Spot, Written, COLS};
use lite_ui::text::{baseline, wrap, wrap_balanced, Metrics, Spaced};
use lite_ui::thread::Sound;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{access, theme, Canvas, Key, Text, Weight, R};

use crate::cards::{hex, Look, RADIUS};
use crate::day::{self, Day, Face, Part, Thing};
use crate::feeds::Feeds;

/// A card under the pointer.
const BRIGHT: f32 = 1.06;
/// Between two parts of the day on the thread.
const GAP: f32 = 190.0;
/// How large a scene is that has the whole screen.
const BIG: f32 = 4.3;
/// The hour comes back when nobody moved for so long.
const IDLE: f64 = 60.0;
/// After this nobody is there, and nothing moves.
const AWAY: f64 = 900.0;
const FLY: f64 = 0.9;
const SIGNAL: f64 = 2.6;
/// The seconds between two frames when only what is live moves, and on the first look.
const REST: f32 = 0.05;
const WATER: f32 = 0.033;

/// What the first screen asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Ask(String),
    /// These words are being written: what do they find?
    Find(String),
    Open(Open),
    /// One of the things that were found.
    Go(Box<Moment>),
    Tick(String, bool),
    Look(Look),
    /// The thread of the day.
    Day,
    /// The assistant is no longer waited for.
    Stop,
    /// The count is over: the recording begins.
    Record,
}

/// What the assistant answers in light.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub scene: Scene,
    pub number: String,
    pub color: u32,
    pub title: String,
    pub line: String,
    /// It found nothing.
    pub none: bool,
    pub open: Open,
}

/// Something the computer has to say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Signal {
    pub scene: Scene,
    pub number: String,
    pub color: u32,
    pub name: String,
    pub line: String,
    /// The thread is lit as far as this.
    pub level: Option<f32>,
    /// 3, 2, 1, and it begins.
    pub count: bool,
    /// A notification's number: a touch opens it.
    pub open: Open,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Who {
    Hour,
    Thing(usize, String),
    Clump(String),
    Her,
}

/// The conversation that has the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Talk {
    typing: bool,
    busy: bool,
    done: bool,
    none: bool,
    gone: bool,
}

/// The assistant's own light.
#[derive(Clone, Debug, Default)]
struct Her {
    a: Answer,
    /// Its number, for a moment.
    say: bool,
    fell: Option<f64>,
    /// It stands on the thread.
    kept: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Words,
    Say(bool),
    Fallen,
    Answer,
    Signal,
    Count(u8),
}

struct Card {
    part: usize,
    key: String,
    area: R,
    cells: Place,
    pm: Option<Rc<Pixmap>>,
    taps: Vec<(R, String, bool)>,
    stale: bool,
    on: bool,
    since: f64,
    wait: f64,
    /// Where it was and how much it was seen when it began to move.
    from: (f32, f32),
    /// Its own surface, and which picture is on it: that of the look before last, or a bright one.
    sprite: Option<(Sprite, Option<Picture>, bool)>,
}

/// What is in sight of a thing: all that its dots need.
struct Seen {
    scene: Scene,
    number: String,
    /// Its number now, not its scene.
    flat: bool,
    live: bool,
    color: Color,
    big: String,
    line: String,
    open: Open,
}

struct Sig {
    s: Signal,
    end: f64,
}

/// The small light over the thread.
#[derive(Default)]
struct Peek {
    dots: Small,
    a: f32,
    x: f32,
    wide: f32,
    t: f32,
    last: Option<(Scene, String, Color, String, String, Option<f32>)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Frame {
    w: f32,
    h: f32,
    k: f32,
    cols: usize,
    rows: usize,
}

impl Frame {
    fn new(w: f32, h: f32) -> Frame {
        if w < h * 0.9 {
            Frame { w, h, k: (w / 600.0).min(h / 1100.0).clamp(0.55, 1.6), cols: 2, rows: 5 }
        } else {
            Frame { w, h, k: (w / 1140.0).min(h / 790.0).clamp(0.55, 1.6), cols: 4, rows: 3 }
        }
    }

    /// From the bottom of the drawing, and from its middle.
    fn low(&self, y: f32) -> f32 {
        self.h - (790.0 - y) * self.k
    }

    fn mid(&self, y: f32) -> f32 {
        (self.h - 790.0 * self.k) / 2.0 + y * self.k
    }

    fn side(&self) -> f32 {
        if self.cols == 2 { 28.0 * self.k } else { 50.0 * self.k }
    }

    fn cell(&self, (x, y, w, h): Place) -> R {
        let (k, side, g) = (self.k, self.side(), 12.0 * self.k);
        let cw = (self.w - 2.0 * side - g * (self.cols - 1) as f32) / self.cols as f32;
        let rh = (self.h - (92.0 + 142.0) * k - g * (self.rows - 1) as f32) / self.rows as f32;
        (side + x as f32 * (cw + g), 92.0 * k + y as f32 * (rh + g), w as f32 * (cw + g) - g, h as f32 * (rh + g) - g)
    }

    /// A scene as large as the screen.
    fn big(&self) -> f32 {
        (BIG * self.k).min(self.w * 0.94 / 210.0)
    }
}

fn unit(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn between(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgba(mix(a.red(), b.red(), t), mix(a.green(), b.green(), t), mix(a.blue(), b.blue(), t), 1.0).unwrap_or(a)
}

/// The same to the eye.
fn near(a: Color, b: Color) -> bool {
    [a.red() - b.red(), a.green() - b.green(), a.blue() - b.blue()].iter().all(|d| d.abs() < 0.004)
}

fn inside(r: R, x: f32, y: f32) -> bool {
    x >= r.0 && y >= r.1 && x < r.0 + r.2 && y < r.1 + r.3
}

/// The curve of a widget that comes: at once far, then slowly there.
fn settle(x: f32) -> f32 {
    // cubic-bezier(.16, 1, .3, 1)
    let x = unit(x);
    let at = |a: f32, b: f32, t: f32| 3.0 * a * t * (1.0 - t).powi(2) + 3.0 * b * t * t * (1.0 - t) + t.powi(3);
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..14 {
        let m = (lo + hi) / 2.0;
        if at(0.16, 0.3, m) < x { lo = m } else { hi = m }
    }
    at(1.0, 1.0, (lo + hi) / 2.0)
}

/// All that the picture under the dots is made of, besides what sets [`Light::all`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Still {
    u: f32,
    tint: [u8; 3],
    words: f32,
    cam: f32,
    hush: f32,
    peek: (f32, f32, f32),
    caret: bool,
    /// The time, while cards are on their way.
    cards: f64,
}

pub struct Light {
    pub win: Option<Id>,
    /// What time brought: taken after a [`Light::tick`].
    pub act: Option<Act>,
    open: bool,
    pub look: Look,
    pub still: bool,
    f: Frame,
    day: Day,
    /// The part one is at, and where the thread is on its way there.
    m: usize,
    cam: f32,
    /// The hour, or another thing, has the whole screen.
    home: bool,
    big: Who,
    up: bool,
    words: f32,
    clock: f64,
    went: Option<f64>,
    born: f64,
    moved: f64,
    idle: f64,
    left: Option<f64>,
    steps: Vec<(f64, Step)>,
    fields: HashMap<Who, (Field, bool)>,
    written: HashMap<(String, bool), Rc<Written>>,
    cards: Vec<Card>,
    talk: Option<Talk>,
    her: Her,
    /// What is written, or heard so far, and the answer that waits for its moment.
    typed: String,
    ready: Option<Answer>,
    /// When it began to think, not to answer at once.
    thought: f64,
    /// While words are written they make the thread move.
    spoke: f64,
    voice: Option<f32>,
    pub sound: Sound,
    pub asked: bool,
    /// The chat its next question goes on in.
    pub chat: String,
    found: Vec<Moment>,
    /// Which of the found things Enter opens.
    pick: Option<usize>,
    near: Option<Who>,
    sig: Option<Sig>,
    next: Option<Signal>,
    peek: Peek,
    recording: bool,
    pointer: (f32, f32),
    over: Option<usize>,
    press: Option<(f32, f32)>,
    wheel: (f32, f64),
    loud: f32,
    hear: f32,
    scene: f32,
    lit: f32,
    level: f32,
    hush: f32,
    tint: Color,
    odd: bool,
    all: bool,
    places: Vec<(R, Who)>,
    picks: Vec<R>,
    glow: Option<([u8; 3], u32, Pixmap)>,
    /// The dark with the light of the hour on it, while that does not change.
    dusk: Option<(Look, [u8; 3], Pixmap)>,
    calm: bool,
    /// The dots are on a surface of their own, from [`Light::dots`].
    split: bool,
    /// So do the cards: the compositor moves them.
    lifted: bool,
    /// They moved since they were laid the last time.
    pub fresh: bool,
    /// The time the things of the board have not moved on for.
    lag: f32,
    was: Still,
    /// The time since the last picture at rest, and what drawing one takes, in seconds.
    held: f32,
    cost: f32,
    spent: f32,
}

impl Light {
    pub fn new() -> Light {
        Light {
            win: None,
            act: None,
            open: false,
            look: Look::default(),
            still: false,
            f: Frame::default(),
            day: Day::default(),
            m: 0,
            cam: 0.0,
            home: true,
            big: Who::Hour,
            up: false,
            words: 0.0,
            clock: 0.0,
            went: None,
            born: 0.0,
            moved: 0.0,
            idle: 0.0,
            left: None,
            steps: Vec::new(),
            fields: HashMap::new(),
            written: HashMap::new(),
            cards: Vec::new(),
            talk: None,
            her: Her::default(),
            typed: String::new(),
            ready: None,
            thought: 0.0,
            spoke: 0.0,
            voice: None,
            sound: Sound::default(),
            asked: false,
            chat: String::new(),
            found: Vec::new(),
            pick: None,
            near: None,
            sig: None,
            next: None,
            peek: Peek::default(),
            recording: false,
            pointer: (-1.0, -1.0),
            over: None,
            press: None,
            wheel: (0.0, 0.0),
            loud: 0.0,
            hear: 0.0,
            scene: 0.0,
            lit: 0.0,
            level: 0.0,
            hush: 0.0,
            tint: hex(day::BLUE),
            odd: false,
            all: true,
            places: Vec::new(),
            picks: Vec::new(),
            glow: None,
            dusk: None,
            calm: false,
            split: false,
            fresh: false,
            lifted: false,
            lag: 0.0,
            was: Still::default(),
            held: 0.0,
            cost: 0.0,
            spent: 0.0,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn is_recording(&self) -> bool {
        self.recording
    }

    /// What it shows now, in words: the assistant is asked about it.
    pub fn says(&self) -> String {
        let Some(p) = self.day.parts.iter().find(|p| p.now) else { return String::new() };
        let mut v = vec![format!("{}, {}", p.date, p.hour)];
        for o in &p.things {
            let mut w: Vec<&str> = Vec::new();
            for s in [&o.name, &o.value, &o.big, &o.line] {
                if !s.is_empty() && !w.contains(&s.as_str()) {
                    w.push(s);
                }
            }
            v.push(w.join(" | ").chars().take(160).collect());
        }
        v.join("\n")
    }

    pub fn typed(&self) -> &str {
        &self.typed
    }

    /// Whether the assistant has the screen.
    pub fn talking(&self) -> bool {
        self.open && self.talk.is_some()
    }

    /// The last window went away, or the session began. After a short while one is back
    /// where one was; later it opens on the hour.
    pub fn show(&mut self) {
        if self.open {
            return;
        }
        self.open = true;
        self.all = true;
        if self.left.is_none_or(|l| self.clock - l > 600.0) {
            self.start();
        } else {
            self.idle = self.clock;
            self.away();
            (self.home, self.big, self.went, self.up) = (false, Who::Hour, None, true);
            self.moved = self.clock;
            self.cards.iter_mut().for_each(|c| (c.on, c.since, c.from) = (false, f64::MIN, (0.0, 0.0)));
            self.deal();
        }
    }

    pub fn hide(&mut self) {
        if self.open {
            self.open = false;
            self.left = Some(self.clock);
            self.away();
            self.fields.clear();
            self.cards.iter_mut().for_each(|c| (c.pm, c.sprite) = (None, None));
            (self.sig, self.next, self.near, self.over, self.press) = (None, None, None, None, None);
        }
    }

    /// From the first moment.
    fn start(&mut self) {
        self.away();
        self.steps.clear();
        self.her = Her::default();
        (self.home, self.big, self.went, self.up) = (true, Who::Hour, None, self.still);
        self.m = self.now();
        self.cam = self.m as f32;
        (self.born, self.idle, self.words) = (self.clock, self.clock, 0.0);
        self.fields.clear();
        self.later(0.95, Step::Words);
        self.deal();
    }

    fn away(&mut self) {
        (self.talk, self.ready, self.voice) = (None, None, None);
        self.typed.clear();
        self.found.clear();
        self.pick = None;
        self.asked = false;
        self.chat.clear();
        self.sound.end();
    }

    fn later(&mut self, s: f64, step: Step) {
        self.steps.push((self.clock + if self.still && step == Step::Words { 0.0 } else { s }, step));
    }

    fn now(&self) -> usize {
        self.day.parts.iter().position(|p| p.now).unwrap_or(0)
    }

    fn part(&self) -> Option<&Part> {
        self.day.parts.get(self.m)
    }

    fn thing(&self, part: usize, key: &str) -> Option<&Thing> {
        self.day.parts.get(part)?.things.iter().find(|t| t.key == key)
    }

    /// What there is changed.
    pub fn set(&mut self, d: Day) {
        if d == self.day {
            return;
        }
        let first = self.day.parts.is_empty();
        let was = self.now();
        let old = std::mem::replace(&mut self.day, d);
        if first || self.m == was {
            // Now is another part of the day.
            self.m = self.now();
        }
        if first {
            self.cam = self.m as f32;
        }
        let there = match &self.big {
            Who::Thing(p, k) => self.thing(*p, k).is_some_and(Thing::dots),
            Who::Clump(k) => self.day.clumps.iter().any(|c| c.thing.key == *k),
            _ => true,
        };
        if !there {
            self.big = Who::Hour;
        }
        self.fields.values_mut().for_each(|f| f.1 = false);
        self.lay(Some(&old));
    }

    pub fn dress(&mut self, l: Look) {
        self.look = l;
        self.cards.iter_mut().for_each(|c| c.stale = true);
        self.glow = None;
        self.all = true;
    }

    pub fn resize(&mut self, w: f32, h: f32) {
        let f = Frame::new(w, h);
        if f != self.f {
            self.f = f;
            self.lay(None);
        }
    }

    /// A picture came.
    pub fn fed(&mut self) {
        for c in &mut self.cards {
            c.stale |= self.day.parts.get(c.part).and_then(|p| p.things.iter().find(|t| t.key == c.key)).is_some_and(|t| matches!(t.face, Face::Picture { .. }));
        }
        self.all = true;
    }

    /// The widgets of every part take their places.
    fn lay(&mut self, old: Option<&Day>) {
        self.all = true;
        if self.f.w < 1.0 {
            return;
        }
        let mut was = std::mem::take(&mut self.cards);
        for (i, p) in self.day.parts.iter().enumerate() {
            // Few things may be taller: no hole is left under the small ones.
            let few = p.things.len() <= 4;
            let wishes: Vec<Wish> = p.things.iter().map(|t| if few { Wish { most: (t.wish.most.0, t.wish.most.1.max(2)), ..t.wish } } else { t.wish }).collect();
            for (o, at) in p.things.iter().zip(lay(&wishes, self.f.cols, self.f.rows)) {
                let Some(cells) = at else { continue };
                let area = self.f.cell(cells);
                let card = match was.iter().position(|c| c.part == i && c.key == o.key) {
                    Some(j) => {
                        let c = was.remove(j);
                        let same = c.area == area && old.is_some_and(|d| d.parts.get(i).is_some_and(|p| p.things.contains(o)));
                        Card { area, cells, stale: c.stale || !same, ..c }
                    }
                    None => Card { part: i, key: o.key.clone(), area, cells, pm: None, taps: Vec::new(), stale: true, on: false, since: f64::MIN, wait: 0.0, from: (0.0, 0.0), sprite: None },
                };
                self.cards.push(card);
            }
        }
        self.over = None;
        self.deal();
    }

    /// The widgets of the part one is at come out of the thread, the others go back.
    fn deal(&mut self) {
        let mut n = 0;
        for i in 0..self.cards.len() {
            let on = self.open && !self.home && self.up && self.cards[i].part == self.m;
            if on != self.cards[i].on {
                let from = self.spread(&self.cards[i]);
                let c = &mut self.cards[i];
                (c.on, c.from, c.since) = (on, from, self.clock);
                c.wait = if on { f64::from(n) * 0.055 } else { 0.0 };
            }
            n += i32::from(on);
        }
        self.all = true;
    }

    /// How far a card is out of the thread, and how much of it is seen.
    fn spread(&self, c: &Card) -> (f32, f32) {
        let to = if c.on { 1.0 } else { 0.0 };
        if self.still {
            return (to, to);
        }
        let s = (self.clock - c.since - c.wait).max(0.0) as f32;
        (mix(c.from.0, to, settle(s / 0.7)), mix(c.from.1, to, unit(s / 0.4)))
    }

    fn row(&self) -> Vec<Who> {
        let own = self.part().into_iter().flat_map(|p| p.things.iter()).filter(|t| t.dots() && self.cards.iter().any(|c| c.part == self.m && c.key == t.key));
        std::iter::once(Who::Hour).chain(own.map(|t| Who::Thing(self.m, t.key.clone()))).collect()
    }

    fn tone(&self, c: u32) -> Color {
        let c = hex(c);
        if self.look == Look::Light { Color::from_rgba(c.red() * 0.66, c.green() * 0.66, c.blue() * 0.66, 1.0).unwrap_or(c) } else { c }
    }

    fn seen(&self, w: &Who) -> Option<Seen> {
        let now = chrono::Local::now().timestamp();
        let of = |t: &Thing, flat: bool| Seen { scene: t.scene, number: t.number.text(now), flat: flat && t.number != day::Number::None, live: t.live, color: self.tone(t.color), big: t.big.clone(), line: t.line.clone(), open: t.open.clone() };
        Some(match w {
            Who::Hour => {
                let p = self.part()?;
                Seen { scene: Scene::Empty, number: p.hour.clone(), flat: true, live: true, color: if self.look == Look::Light { mix_ok(self.tone(p.color), hex(0x17181c), if self.home { 0.0 } else { 0.9 }) } else { hex(p.color) }, big: p.hello.clone(), line: p.line.clone(), open: Open::Nothing }
            }
            Who::Thing(p, k) => {
                let over = !self.home && self.over.and_then(|i| self.cards.get(i)).is_some_and(|c| c.part == *p && c.key == *k);
                of(self.thing(*p, k)?, over)
            }
            Who::Clump(k) => of(&self.day.clumps.iter().find(|c| c.thing.key == *k)?.thing, false),
            Who::Her => {
                let a = &self.her.a;
                Seen { scene: a.scene, number: a.number.clone(), flat: self.her.say && !a.number.is_empty(), live: true, color: self.tone(a.color), big: if self.talk.is_some_and(|t| !t.done) { self.typed.clone() } else { a.title.clone() }, line: a.line.clone(), open: a.open.clone() }
            }
        })
    }

    /// Where a thing's own light is on the board: its middle, its top, how large, on which card.
    fn place(&self, w: &Who, seen: &Seen) -> (f32, f32, f32, Color, Option<(R, bool)>) {
        let (f, k) = (self.f, self.f.k);
        match w {
            Who::Hour => {
                let wide = self.written.get(&(seen.number.clone(), true)).map_or(160.0, |w| w.wide);
                (f.w - f.side() - wide / 2.0 * 0.72 * k, 21.0 * k, 0.72 * k, if self.look == Look::Light { hex(0x17181c) } else { seen.color }, None)
            }
            Who::Thing(p, key) => {
                let Some((c, t)) = self.cards.iter().find(|c| c.part == *p && c.key == *key).zip(self.thing(*p, key)) else { return (f.w / 2.0, f.low(732.0), 0.18 * k, seen.color, None) };
                let (x, y, w, h) = c.area;
                let (wide, tall) = (w / h > 2.0, c.cells.3 > 1);
                let color = if self.look == Look::Color && t.filled { hex(0x15161a) } else { seen.color };
                (x + w * if wide { 0.68 } else if tall { 0.5 } else { 0.57 }, y + if tall { 52.0 * k } else { 0.0 }, h / 100.0 * if tall { 0.74 } else { 1.0 }, color, Some((c.area, wide)))
            }
            _ => (self.x_of(self.at(w)), f.low(732.0), 0.18 * k, seen.color, None),
        }
    }

    /// Where on the thread a thing is, in parts of the day.
    fn at(&self, w: &Who) -> f32 {
        match w {
            Who::Clump(k) => self.day.clumps.iter().find(|c| c.thing.key == *k).map_or(self.cam, |c| c.at),
            Who::Her => self.now() as f32 - if self.home { 0.0 } else { 0.15 },
            Who::Thing(p, _) => *p as f32,
            Who::Hour => self.m as f32,
        }
    }

    fn x_of(&self, at: f32) -> f32 {
        self.f.w / 2.0 + (at - self.cam) * GAP * self.f.k
    }

    /// All that stands on the thread: where, its colour, the part of the day it names.
    fn marks(&self) -> Vec<(f32, Color, Option<usize>, Who)> {
        let mut v: Vec<_> = self.day.parts.iter().enumerate().map(|(i, p)| (i as f32, if self.recording && p.now { hex(0xff5a4f) } else { self.tone(p.color) }, Some(i), Who::Hour)).collect();
        v.extend(self.day.clumps.iter().map(|c| (c.at, self.tone(c.thing.color), None, Who::Clump(c.thing.key.clone()))));
        if self.her.kept {
            v.push((self.now() as f32 - 0.15, self.tone(self.her.a.color), None, Who::Her));
        }
        v
    }

    // What the hand does.

    fn pick(&mut self, w: Who) {
        if w != self.big {
            let from = self.fields.get(&self.big).map(|f| f.0.clone());
            let f = self.fields.entry(w.clone()).or_default();
            if let Some(from) = from {
                f.0.take(&from);
            }
            f.1 = false;
            self.big = w;
            self.all = true;
        }
    }

    /// The thing that has the screen goes to its place, and the board is there.
    pub fn land(&mut self) -> Option<Act> {
        if !self.home {
            return None;
        }
        self.steps.clear();
        let mut act = None;
        if let Some(l) = self.talk {
            self.her.fell = None;
            self.her.kept = l.done;
            if l.done && !l.none {
                // The answer is about a thing of now: it goes there.
                let same = |o: &&Thing| o.dots() && std::mem::discriminant(&o.scene) == std::mem::discriminant(&self.her.a.scene) && self.cards.iter().any(|c| c.part == self.m && c.key == o.key);
                if let Some(k) = self.day.parts.get(self.m).and_then(|p| p.things.iter().find(same)).map(|o| o.key.clone()) {
                    self.pick(Who::Thing(self.m, k));
                }
            } else if !l.done {
                self.fields.remove(&Who::Her);
                if l.busy {
                    act = Some(Act::Stop);
                }
                self.big = Who::Hour;
            }
            self.away();
        }
        self.home = false;
        self.went = Some(self.clock);
        let big = self.big.clone();
        self.fields.retain(|w, _| *w == big);
        self.over = None;
        self.up = false;
        self.later(0.43, Step::Words);
        self.deal();
        act
    }

    fn out(&mut self, w: Who) {
        if self.home {
            return;
        }
        self.steps.clear();
        (self.home, self.near, self.sig, self.over) = (true, None, None, None);
        self.her.say = false;
        self.big = w;
        self.went = Some(self.clock);
        self.up = false;
        self.later(0.56, Step::Words);
        self.deal();
    }

    /// One thing or one part of the day back or on.
    pub fn go(&mut self, d: i32) {
        if self.talk.is_some() {
            return;
        }
        if self.home {
            let r = self.row();
            let i = r.iter().position(|w| *w == self.big).unwrap_or(0) as i32;
            self.pick(r[(i + d).clamp(0, r.len() as i32 - 1) as usize].clone());
        } else {
            self.to((self.m as i32 + d).clamp(0, self.day.parts.len() as i32 - 1) as usize);
        }
    }

    fn to(&mut self, i: usize) {
        if i != self.m && i < self.day.parts.len() {
            self.m = i;
            self.big = Who::Hour;
            self.moved = self.clock;
            self.over = None;
            self.deal();
        }
    }

    pub fn moved(&mut self, x: f32, y: f32) {
        if (x, y) != self.pointer {
            self.idle = self.clock;
        }
        self.pointer = (x, y);
        let k = self.f.k;
        if self.home {
            if self.up && self.talk.is_none() && self.press.is_none() {
                if let Some(w) = self.places.iter().find(|p| inside(p.0, x, y)).map(|p| p.1.clone()) {
                    self.pick(w);
                }
            }
            return;
        }
        let over = self.cards.iter().position(|c| c.on && inside(c.area, x, y));
        if over != self.over {
            for i in [over, self.over].into_iter().flatten() {
                if let Some(f) = self.cards.get(i).and_then(|c| self.fields.get_mut(&Who::Thing(c.part, c.key.clone()))) {
                    f.1 = false;
                }
            }
            self.over = over;
            self.all = true;
        }
        let near = if y < self.f.low(712.0) || x < 0.0 { None } else { self.marks().into_iter().map(|m| ((self.x_of(m.0) - x).abs(), m)).filter(|m| m.0 < 26.0 * k).min_by(|a, b| a.0.total_cmp(&b.0)).map(|m| m.1.2.map_or(m.1 .3.clone(), |i| Who::Thing(i, String::new()))) };
        if near != self.near {
            self.near = near;
            self.all = true;
        }
    }

    pub fn press(&mut self, button: u32, x: f32, y: f32) -> Option<Act> {
        self.moved(x, y);
        self.idle = self.clock;
        if button == BTN_RIGHT {
            return Some(Act::Look(self.look.next()));
        }
        if button == BTN_LEFT {
            self.press = Some((x, y));
        }
        None
    }

    pub fn release(&mut self) -> Option<Act> {
        let (px, _) = self.press.take()?;
        let (x, y) = self.pointer;
        let k = self.f.k;
        if (x - px).abs() > 40.0 * k {
            self.go(if x > px { -1 } else { 1 });
            return None;
        }
        // The corners at the left are the way to the day, as on a board.
        if x < 50.0 * k && (y < 50.0 * k || y > self.f.h - 50.0 * k) {
            return Some(Act::Day);
        }
        if let Some(i) = self.picks.iter().position(|r| self.talk.is_some_and(|t| t.typing) && inside(*r, x, y)) {
            return self.found.get(i).map(|m| Act::Go(Box::new(m.clone())));
        }
        if x < self.f.side() || x > self.f.w - self.f.side() {
            self.go(if x < self.f.side() { -1 } else { 1 });
            return None;
        }
        if self.home {
            if self.on_words(x, y) {
                let open = self.seen(&self.big.clone()).map(|s| s.open).filter(|o| *o != Open::Nothing);
                if let Some(o) = open.filter(|_| self.talk.is_none_or(|t| t.done)) {
                    return Some(Act::Open(o));
                }
            }
            return self.land();
        }
        if let Some(s) = self.sig.as_ref().filter(|_| y > self.f.low(655.0) && y < self.f.low(712.0)) {
            return Some(s.s.open.clone()).filter(|o| *o != Open::Nothing).map(Act::Open);
        }
        if let Some(w) = self.near.clone() {
            match w {
                Who::Thing(i, k) if k.is_empty() => self.to(i),
                w => self.out(w),
            }
            return None;
        }
        if let Some(i) = self.cards.iter().position(|c| c.on && inside(c.area, x, y)) {
            let c = &self.cards[i];
            let (ux, uy) = ((x - c.area.0) / k, (y - c.area.1) / k);
            if let Some((_, id, done)) = c.taps.iter().find(|t| inside(t.0, ux, uy)) {
                return Some(Act::Tick(id.clone(), *done));
            }
            let o = self.thing(c.part, &c.key)?;
            if o.dots() {
                let w = Who::Thing(c.part, c.key.clone());
                self.out(w);
                return None;
            }
            return Some(Act::Open(o.open.clone())).filter(|_| o.open != Open::Nothing);
        }
        if y < 86.0 * k && x > self.f.w - 340.0 * k {
            self.out(Who::Hour);
        }
        None
    }

    fn on_words(&self, x: f32, y: f32) -> bool {
        let k = self.f.k;
        y > self.f.mid(466.0) && y < self.f.mid(565.0) && (x - self.f.w / 2.0).abs() < 330.0 * k
    }

    pub fn scroll(&mut self, dy: f32) {
        self.idle = self.clock;
        if self.clock - self.wheel.1 > 0.22 {
            self.wheel.0 = 0.0;
        }
        self.wheel.0 += dy;
        let since = self.clock - self.wheel.1;
        self.wheel.1 = self.clock;
        if (self.wheel.0.abs() >= 40.0 || dy.abs() >= 14.0) && (since > 0.12 || self.wheel.0.abs() >= 60.0) {
            self.go(self.wheel.0.signum() as i32);
            self.wheel.0 = 0.0;
        }
    }

    pub fn paste(&mut self, s: &str) -> Option<Act> {
        self.begin(true);
        self.typed.extend(s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(2000));
        self.wrote()
    }

    /// The words changed: the thread moves with them, and what they find is looked for.
    fn wrote(&mut self) -> Option<Act> {
        self.spoke = self.clock + 0.17;
        self.all = true;
        if self.typed.is_empty() {
            self.found.clear();
            self.pick = None;
        }
        Some(Act::Find(self.typed.clone()))
    }

    pub fn key(&mut self, k: &Key) -> Option<Act> {
        use lite_ui::keys::code;
        self.idle = self.clock;
        self.all = true;
        let typing = self.talk.is_some_and(|t| t.typing);
        match k.code {
            code::ESC if self.talk.is_some() => return self.land(),
            code::ESC => self.out(Who::Hour),
            code::ENTER if typing => {
                if let Some(m) = self.pick.and_then(|i| self.found.get(i)) {
                    return Some(Act::Go(Box::new(m.clone())));
                }
                let s = self.typed.trim().to_string();
                if let Some(l) = Look::ALL.into_iter().find(|l| l.name().eq_ignore_ascii_case(&s)) {
                    self.land();
                    return Some(Act::Look(l));
                }
                return (!s.is_empty()).then_some(Act::Ask(s));
            }
            code::ENTER if self.home => return self.land(),
            code::ENTER => {
                if let Some(c) = self.over.and_then(|i| self.cards.get(i)) {
                    let w = Who::Thing(c.part, c.key.clone());
                    if self.thing(c.part, &c.key).is_some_and(Thing::dots) {
                        self.out(w);
                    }
                }
            }
            code::BACKSPACE if typing => {
                if k.ctrl {
                    let cut = self.typed.trim_end().rfind(' ').map_or(0, |i| i + 1);
                    self.typed.truncate(cut);
                } else {
                    self.typed.pop();
                }
                return self.wrote();
            }
            code::LEFT | code::UP | code::RIGHT | code::DOWN => {
                let d = if matches!(k.code, code::LEFT | code::UP) { -1 } else { 1 };
                if typing {
                    // Among what was found; before the first one it is a question again.
                    let i = self.pick.map_or(-1, |p| p as i32) + d;
                    self.pick = (i >= 0 && !self.found.is_empty()).then(|| (i as usize).min(self.found.len() - 1));
                } else {
                    self.go(d);
                }
            }
            _ => {
                let c = k.ch.filter(|c| !c.is_control() && !k.ctrl && !k.alt)?;
                if !typing && c == ' ' {
                    return None;
                }
                if !typing {
                    self.begin(true);
                }
                if self.typed.len() < 2000 {
                    self.typed.push(c);
                }
                return self.wrote();
            }
        }
        None
    }

    // The assistant: the thread listens, gathers to think, and takes the shape of the answer.

    /// It listens, to what is written or said.
    fn begin(&mut self, typing: bool) {
        self.idle = self.clock;
        self.all = true;
        if self.talk.is_some_and(|t| t.typing) {
            return;
        }
        let was = self.home;
        self.steps.clear();
        let old = self.fields.get(&self.big).map(|f| f.0.clone()).filter(|_| was);
        if !was {
            self.went = Some(self.clock);
        }
        self.m = self.now();
        self.home = true;
        self.talk = Some(Talk { typing, ..Default::default() });
        (self.sig, self.near, self.over, self.ready) = (None, None, None, None);
        self.typed.clear();
        self.her = Her { a: Answer { color: day::BLUE, ..Default::default() }, ..Default::default() };
        let mut f = Field::default();
        if let Some(o) = &old {
            f.take(o);
        }
        self.fields.insert(Who::Her, (f, false));
        self.big = Who::Her;
        self.up = was;
        if !was {
            self.later(0.35, Step::Words);
        }
        self.deal();
    }

    /// It was called, or a level or some words of what is said came; both `None`: no longer.
    pub fn hear(&mut self, level: Option<f32>, words: Option<String>) {
        if level.is_none() && words.is_none() {
            self.voice = None;
            if self.talk.is_some_and(|t| t.typing) && self.typed.is_empty() {
                self.land();
            }
            return;
        }
        self.begin(true);
        self.voice = level;
        if let Some(w) = words {
            self.typed = w;
            self.spoke = self.clock + 0.3;
        }
        self.all = true;
    }

    /// The question is with the assistant.
    pub fn asking(&mut self, words: &str) {
        self.begin(false);
        self.talk = Some(Talk { busy: true, ..Default::default() });
        self.typed = words.into();
        self.found.clear();
        self.pick = None;
        self.voice = None;
        self.asked = true;
        self.thought = self.clock;
        self.her.a.scene = Scene::Think;
        self.all = true;
    }

    /// The answer. It thinks for a moment at least: its light has to gather.
    pub fn answer(&mut self, a: Answer) {
        self.asked = false;
        if self.talk.is_none() {
            return;
        }
        let wait = (1.2 - (self.clock - self.thought)).max(0.0);
        self.ready = Some(a);
        self.later(wait, Step::Answer);
    }

    fn answered(&mut self) {
        let Some(a) = self.ready.take() else { return };
        self.idle = self.clock;
        self.all = true;
        if a.none && self.her.a.scene != Scene::Seek {
            // It looks for it once more, and then it says so.
            self.her.a.scene = Scene::Seek;
            self.her.a.color = day::SKY;
            self.ready = Some(a);
            self.later(1.3, Step::Answer);
            return;
        }
        self.talk = Some(Talk { busy: true, done: true, none: a.none, ..Default::default() });
        self.spoke = self.clock + (a.title.chars().count() + a.line.chars().count()) as f64 * 0.048;
        let none = a.none;
        self.her.a = Answer { scene: if none { Scene::Seek } else { a.scene }, ..a };
        self.her.kept = true;
        if let Some(f) = self.fields.get_mut(&Who::Her) {
            f.0.t = 0.0;
        }
        if none {
            self.her.fell = Some(self.clock);
            self.later(1.3, Step::Fallen);
        } else {
            self.later(2.6, Step::Say(true));
            self.later(5.2, Step::Say(false));
        }
    }

    /// What the words being written name here; `sure`: the first one is what is meant.
    pub fn found(&mut self, rows: Vec<Moment>, sure: bool) {
        if self.talk.is_some_and(|t| t.typing) && !self.typed.is_empty() {
            self.found = rows;
            self.pick = (sure && !self.found.is_empty()).then_some(0);
            self.all = true;
        }
    }

    // What the computer has to say.

    pub fn tell(&mut self, s: Signal) {
        if self.talk.is_some() {
            return;
        }
        if s.count {
            self.steps.retain(|x| !matches!(x.1, Step::Count(_)));
        }
        self.next = Some(s);
        // With nobody there it is still seen, then the hour comes back.
        self.idle = self.idle.max(self.clock - IDLE + 8.0);
        if self.home {
            self.land();
            self.later(0.95, Step::Signal);
        } else {
            self.told();
        }
    }

    fn told(&mut self) {
        let Some(s) = self.next.take() else { return };
        // The same level again goes on from where it is.
        let same = self.sig.as_ref().is_some_and(|o| std::mem::discriminant(&o.s.scene) == std::mem::discriminant(&s.scene));
        if !same {
            self.peek.t = 0.0;
        }
        if s.count {
            self.later(0.8, Step::Count(2));
            self.later(1.6, Step::Count(1));
            self.later(2.4, Step::Count(0));
        }
        self.sig = Some(Sig { end: self.clock + if s.count { 5.2 } else { SIGNAL }, s });
        self.all = true;
    }

    pub fn recording(&mut self, on: bool) {
        if self.recording != on {
            self.recording = on;
            self.all = true;
        }
    }

    // Time.

    /// Something is on its way.
    fn busy(&self) -> bool {
        let c = self.clock;
        self.went.is_some_and(|w| c - w < FLY + 0.05)
            || c - self.born < 2.4
            || c - self.moved < 1.3
            || self.talk.is_some()
            || self.sig.is_some()
            || self.near.is_some()
            || self.peek.a > 0.01
            || self.lit > 0.01
            || self.sound.moving()
            || (self.cam - self.m as f32).abs() > 0.001
            || (self.words - f32::from(u8::from(self.up))).abs() > 0.001
            || (self.scene - f32::from(u8::from(self.big != Who::Hour))).abs() > 0.01
            || self.cards.iter().any(|k| c - k.since < 0.75 + k.wait)
    }

    pub fn moving(&self) -> bool {
        self.open && !self.still && self.busy()
    }

    pub fn wake_in(&self) -> Option<Duration> {
        if !self.open {
            return None;
        }
        if self.moving() {
            return Some(Duration::ZERO);
        }
        let mut v: Vec<f64> = self.steps.iter().map(|s| (s.0 - self.clock).max(0.0)).collect();
        v.extend(self.sig.as_ref().map(|s| (s.end - self.clock).max(0.0)));
        let quiet = self.clock - self.idle;
        if !self.home && quiet < IDLE {
            v.push(IDLE - quiet);
        }
        if !self.still && quiet < AWAY {
            v.push(f64::from((self.pause() - self.held).max(0.002)));
        }
        v.into_iter().min_by(f64::total_cmp).map(Duration::from_secs_f64)
    }

    /// From a picture at rest to the next: a quarter of the time is for drawing, at most.
    fn pause(&self) -> f32 {
        (if self.home { WATER } else { REST }).max(self.cost * 4.0).min(0.1)
    }

    fn written(&mut self, text: &mut Text, s: &str, hour: bool) -> Rc<Written> {
        if self.written.len() > 80 {
            self.written.clear();
        }
        self.written.entry((s.to_string(), hour)).or_insert_with(|| Rc::new(Written::new(text, s, hour))).clone()
    }

    /// How much of the board there is, 0 with something large and 1 at its place.
    fn turned(&self) -> f32 {
        let end = if self.home { 0.0 } else { 1.0 };
        let Some(w) = self.went.filter(|_| !self.still) else { return end };
        let k = unit(((self.clock - w) / FLY) as f32);
        let e = if k < 0.5 { 4.0 * k.powi(3) } else { 1.0 - (2.0 - 2.0 * k).powi(3) / 2.0 };
        if self.home { 1.0 - e } else { e }
    }

    /// Goes on by `dt` seconds; what has to be painted.
    pub fn tick(&mut self, dt: f32, text: &mut Text) -> Vec<R> {
        self.clock += f64::from(dt);
        if !self.open || self.f.w < 1.0 || self.day.parts.is_empty() {
            return Vec::new();
        }
        let quiet = !self.busy() && !self.all && !std::mem::take(&mut self.odd);
        if quiet && self.clock - self.idle > AWAY && !self.home {
            self.out(Who::Hour);
        }
        if quiet && (self.still || self.clock - self.idle > AWAY) && self.steps.is_empty() && self.sig.is_none() {
            return Vec::new();
        }
        // At rest it is slower than the screen, more so where drawing takes long.
        self.held += dt;
        if quiet && self.calm && self.sig.is_none() && self.steps.iter().all(|s| s.0 > self.clock) && self.held < self.pause() - 0.004 {
            return Vec::new();
        }
        let dt = std::mem::take(&mut self.held).min(0.1);
        self.fresh = true;
        self.cost = if self.cost == 0.0 { self.spent } else { mix(self.cost, self.spent, 0.2) };
        self.spent = 0.0;
        let c = self.clock;
        let due: Vec<Step> = self.steps.iter().filter(|s| s.0 <= c).map(|s| s.1).collect();
        self.steps.retain(|s| s.0 > c);
        for s in due {
            self.step(s);
        }
        if !self.home && c - self.idle > IDLE && !self.still {
            self.out(Who::Hour);
        }
        if self.sig.as_ref().is_some_and(|s| s.end <= c) {
            self.sig = None;
            self.all = true;
        }
        let still = self.still;
        let ease = |x: f32, to: f32, r: f32| if still || (to - x).abs() < 0.001 { to } else { x + (to - x) * (1.0 - (1.0 - r).powf(dt * 60.0)) };
        self.sound.tick(dt);
        let ph = if still { 4.0 } else { c as f32 };
        // The voice itself, or, for words that are only written, their rhythm.
        let heard = self.voice.map(|v| 0.25 + v * 0.75).unwrap_or(if c < self.spoke { 0.25 + 0.75 * ((ph * 7.3).sin() * (ph * 3.1 + 1.0).sin()).abs() } else { 0.0 });
        let heard = if self.sound.moving() { let r = self.sound.reach(0.0, 60.0); r.1.max(-r.0).max(heard * 0.3) } else { heard };
        self.loud = ease(self.loud, heard, 0.25);
        self.hear = ease(self.hear, f32::from(u8::from(self.talk.is_some_and(|t| t.typing || !t.busy || t.gone))), 0.12);
        self.scene = ease(self.scene, f32::from(u8::from(self.big != Who::Hour)), 0.12);
        self.cam = ease(self.cam, self.m as f32, 0.1);
        self.words = if still { f32::from(u8::from(self.up)) } else { unit(self.words + if self.up { dt } else { -dt } / 0.5) };
        let u = self.turned();
        if u <= 0.0 || u >= 1.0 {
            self.went = self.went.filter(|w| c - w < FLY + 0.05);
        }

        // The small light over the thread.
        let shown = if self.home { None } else { self.peeked() };
        if let Some(s) = &shown {
            self.peek.t += dt;
            if let Some(l) = s.5 {
                self.level = if self.lit < 0.02 { l } else { ease(self.level, l, 0.2) };
            }
        }
        self.lit = ease(self.lit, f32::from(u8::from(shown.as_ref().is_some_and(|s| s.5.is_some()))), 0.12);
        let was = self.peek.a;
        self.peek.a = ease(self.peek.a, f32::from(u8::from(shown.is_some())), if shown.is_some() { 0.16 } else { 0.12 });
        // (The sentence comes back when that has gone.)
        self.hush = ease(self.hush, f32::from(u8::from(shown.is_some() || self.peek.a > 0.15)), 0.16);
        if let Some(s) = shown {
            let x = if self.sig.is_some() { self.f.w / 2.0 - 70.0 * self.f.k } else { self.near.as_ref().map_or(self.f.w / 2.0, |w| self.x_of(self.at(w))) };
            self.peek.x = if was < 0.2 { x } else { ease(self.peek.x, x, 0.2) };
            self.peek.last = Some(s);
        } else if self.peek.a < 0.01 {
            self.peek.last = None;
            self.peek.dots.clear();
        }
        if let Some((scene, number, ..)) = self.peek.last.clone() {
            let w = (!number.is_empty()).then(|| self.written(text, &number, false));
            let far = self.peek.dots.turn(&w.as_deref().map_or(Sight::Scene(scene), Sight::Words), self.peek.t, dt, still);
            self.peek.wide = if self.peek.wide < 1.0 { far } else { ease(self.peek.wide, far, 0.2) };
        }

        // The dots of every thing in sight.
        let mut areas = Vec::new();
        let age = ((c - self.born) * 1000.0) as f32;
        let full = self.home || u < 1.0;
        let mut row = if u > 0.97 || !self.home { self.row() } else { Vec::new() };
        row.retain(|w| *w != self.big);
        let color = self.seen(&self.big.clone()).map(|s| s.color);
        if let Some(to) = color {
            let r = if still { 1.0 } else { 1.0 - 0.91f32.powf(dt * 60.0) };
            let was = self.tint;
            self.tint = between(self.tint, to, r);
            self.calm = near(was, to);
            if self.calm {
                self.tint = to;
            }
        }
        let fall = self.her.fell.filter(|_| self.big == Who::Her).is_some();
        // On the board they keep the pace they have at rest, whatever else moves.
        self.lag += dt;
        let dt = if full || still || self.lag >= REST - 0.008 { std::mem::take(&mut self.lag).min(0.1) } else { 0.0 };
        if dt == 0.0 && !still {
            row.clear();
        }
        for (i, w) in std::iter::once(self.big.clone()).chain(row).filter(|_| dt > 0.0 || still).enumerate() {
            let Some(s) = self.seen(&w) else { continue };
            let moves = s.live || (i == 0 && full);
            let done = self.fields.get(&w).is_some_and(|f| f.1);
            if done && !moves || fall && i == 0 {
                continue;
            }
            let word = s.flat.then(|| self.written(text, &s.number, w == Who::Hour));
            let sight = match &word {
                Some(n) if w == Who::Hour => Sight::Hour(n, if self.home { 1.0 } else { 0.0 }),
                Some(n) => Sight::Words(n),
                None => Sight::Scene(s.scene),
            };
            let (x, _, k, _, card) = self.place(&w, &s);
            let whole = full || card.is_none();
            let first = self.home && w == Who::Hour && age < 3000.0 && !still;
            let f = self.fields.entry(w.clone()).or_insert_with(|| {
                let mut d = Field::default();
                d.t = 3.0 + i as f32 * 2.0;
                (d, false)
            });
            if moves {
                f.0.t += dt;
            }
            let lit = |c: usize| {
                if first {
                    return unit((age - 600.0 - c as f32 * 9.0) / 300.0);
                }
                let px = x + (c as f32 - (COLS - 1) as f32 / 2.0) * scene::STEP * k;
                f32::from(u8::from(whole || card.is_none_or(|a| px > a.0 .0 - 4.0 && px < a.0 .0 + a.0 .2 + 4.0)))
            };
            let most = f.0.turn(&sight, dt, if i == 0 && full { 1.0 } else { 1.8 }, still, lit);
            f.1 = most < 0.002;
            if let Some((a, _)) = card {
                areas.push(a);
            } else if w == Who::Hour && !full && most >= 0.002 {
                areas.push((self.f.w - 420.0 * self.f.k, 0.0, 420.0 * self.f.k, 92.0 * self.f.k));
            }
        }
        let all = std::mem::take(&mut self.all);
        // (Once more after the last change.)
        self.odd = self.busy();
        let now = self.stands(u);
        let was = std::mem::replace(&mut self.was, now);
        let whole = vec![(0.0, 0.0, self.f.w, self.f.h)];
        // The small light reaches above its words.
        let low = self.f.low(if self.split { 655.0 } else { 644.0 });
        let bottom = (0.0, low, self.f.w, self.f.h - low);
        if all {
            return whole;
        }
        if self.split {
            return if now == was {
                Vec::new()
            } else if now == (Still { caret: now.caret, ..was }) {
                vec![(0.0, self.f.mid(462.0), self.f.w, 64.0 * self.f.k)]
            } else if now == (Still { words: now.words, hush: now.hush, ..was }) && u >= 1.0 {
                vec![(0.0, 0.0, self.f.w, 92.0 * self.f.k), bottom]
            } else if now == (Still { words: now.words, caret: now.caret, ..was }) && u <= 0.0 {
                vec![(0.0, self.f.mid(462.0), self.f.w, self.f.h - self.f.mid(462.0))]
            } else if !self.home && now == (Still { cam: now.cam, hush: now.hush, peek: now.peek, ..was }) {
                vec![bottom]
            } else {
                whole
            };
        }
        if self.home && u <= 0.0 && self.calm && !fall && now == (Still { caret: now.caret, ..was }) {
            // The hour on its water, or a scene, and the thread that crosses it: not the words.
            let row = self.fields.get(&self.big).map_or(0, |f| f.0.from);
            let thread = if self.tall() { 130.0 } else { 206.0 };
            let top = (self.f.mid(8.0) + (row as f32 - 1.0) * scene::STEP * self.f.big()).min(self.f.mid(thread)).max(0.0);
            let end = self.f.mid(if now.caret == was.caret { 462.0 } else { 526.0 });
            return vec![(0.0, top, self.f.w, end - top)];
        }
        if full || self.busy_board() {
            return whole;
        }
        areas.push(bottom);
        areas
    }

    /// What the picture under the dots shows now.
    fn stands(&self, u: f32) -> Still {
        let c = self.tint.to_color_u8();
        let caret = self.home && self.talk.is_some_and(|t| t.typing) && (self.still || (self.clock % 1.1) < 0.6);
        // As finely as it can be seen: things that ease go on moving long after that.
        let shade = |v: f32| (v * 256.0).round();
        let peek = if self.peek.a > 0.01 { (shade(self.peek.a), self.peek.x.round(), (self.peek.wide * 3.5 * self.f.k).round()) } else { (0.0, 0.0, 0.0) };
        let cards = if !self.lifted && self.cards.iter().any(|k| self.clock - k.since < 0.8 + k.wait) { self.clock } else { 0.0 };
        Still { u, tint: [c.red(), c.green(), c.blue()], words: shade(self.words), cam: if self.home { 0.0 } else { (self.cam * 4.0 * GAP).round() }, hush: shade(self.hush), peek, caret, cards }
    }

    /// The thread moves with a sound, higher than by itself.
    fn tall(&self) -> bool {
        self.hear > 0.02 || self.sound.moving()
    }

    /// Whether the dots go on a surface of their own ([`Light::dots`]) and not on the picture.
    /// True when that is new: the picture has to be painted again.
    pub fn set_split(&mut self, on: bool) -> bool {
        let new = self.split != on;
        self.all |= new;
        self.split = on;
        new
    }

    pub fn is_split(&self) -> bool {
        self.split
    }

    /// Something moves on the board that is not on the thread or in a widget.
    fn busy_board(&self) -> bool {
        let c = self.clock;
        c - self.moved < 1.3 || self.words < 1.0 || self.cards.iter().any(|k| c - k.since < 0.8 + k.wait)
    }

    fn step(&mut self, s: Step) {
        self.all = true;
        match s {
            Step::Words => {
                self.up = true;
                if !self.home {
                    self.moved = self.clock;
                }
                self.deal();
            }
            Step::Say(on) => self.her.say = on && self.talk.is_some(),
            Step::Fallen => {
                if let Some(t) = &mut self.talk {
                    t.gone = true;
                }
                self.her.a.scene = Scene::Empty;
                self.her.fell = None;
                if let Some(f) = self.fields.get_mut(&Who::Her) {
                    f.0.clear();
                }
            }
            Step::Answer => self.answered(),
            Step::Signal => self.told(),
            Step::Count(n) => {
                if let Some(s) = &mut self.sig {
                    s.s.number = if n > 0 { n.to_string() } else { String::new() };
                    if n == 0 {
                        s.s.scene = Scene::Recording;
                        s.s.line = t("lite.thread.light.rec-stop").into();
                        self.act = Some(Act::Record);
                    }
                }
            }
        }
    }

    /// What stands over the thread: a signal, or the thing under the pointer.
    #[allow(clippy::type_complexity)]
    fn peeked(&self) -> Option<(Scene, String, Color, String, String, Option<f32>)> {
        if let Some(Sig { s, .. }) = &self.sig {
            return Some((s.scene, s.number.clone(), self.tone(s.color), s.name.clone(), s.line.clone(), s.level));
        }
        Some(match self.near.as_ref()? {
            Who::Thing(i, _) => {
                let p = self.day.parts.get(*i)?;
                (Scene::Empty, p.hour.clone(), self.tone(p.color), p.hello.clone(), p.line.clone(), None)
            }
            Who::Clump(k) => {
                let o = &self.day.clumps.iter().find(|c| c.thing.key == *k)?.thing;
                (o.scene, String::new(), self.tone(o.color), o.name.clone(), if o.line.is_empty() || o.line == o.value { o.value.clone() } else { format!("{}, {}", o.line, o.value) }, None)
            }
            _ => (self.her.a.scene, String::new(), self.tone(self.her.a.color), self.her.a.title.clone(), self.her.a.line.clone(), None),
        })
    }

    // Drawing.

    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, feeds: Option<&mut Feeds>) {
        let from = Instant::now();
        self.picture(cv, text, feeds);
        self.spent += from.elapsed().as_secs_f32();
    }

    fn picture(&mut self, cv: &mut Canvas, text: &mut Text, feeds: Option<&mut Feeds>) {
        let _own = theme::unscaled();
        if self.f.w < 1.0 || self.day.parts.is_empty() {
            return cv.fill(self.look.ground());
        }
        let u = self.turned();
        self.paint_dark(cv, u);
        self.paint_cards(cv, text, feeds);
        self.paint_board(cv, text);
        self.paint_big(cv, text);
        self.paint_glow(cv, u);
        self.paint_peek(cv, text);
        if !self.split {
            self.lay_dots(cv, u);
        }
    }

    /// The dots, for the surface they have of their own.
    pub fn dots(&mut self, on: &mut List) {
        let from = Instant::now();
        if self.f.w >= 1.0 && !self.day.parts.is_empty() {
            self.lay_dots(on, self.turned());
        }
        self.spent += from.elapsed().as_secs_f32();
    }

    fn lay_dots(&self, cv: &mut impl Paper, u: f32) {
        self.lay_thread(cv, u);
        let p = &self.peek;
        if let Some((_, _, color, ..)) = p.last.as_ref().filter(|_| p.a > 0.01) {
            p.dots.paint(cv, (p.x, mix(self.f.low(741.0), self.f.low(683.0), p.a)), (3.5 * p.a + 0.1) * self.f.k, *color, p.a);
        }
        let Some(big) = self.seen(&self.big) else { return };
        let f = self.f;
        let at = self.place(&self.big, &big);
        let (x, y, k, color, card) = at;
        let fall = self.her.fell.filter(|_| self.big == Who::Her).map_or(0.0, |t| unit(((self.clock - t) / 1.25) as f32).max(0.001));
        let to_thread = matches!(self.big, Who::Clump(_) | Who::Her);
        let gone = if to_thread && u > 0.9 { unit((1.0 - u) * 10.0) } else { 1.0 };
        let beat = 1.0 + if self.talk.is_some_and(|t| t.done) { self.loud * 0.22 } else { 0.0 };
        let hour = self.big == Who::Hour;
        let screen = (0.0, 0.0, f.w, f.h);
        let spot = |s: (f32, f32, f32, Color, Option<(R, bool)>), alpha: f32, z: f32| Spot { x: s.0, y: s.1, k: s.2, color: s.3, alpha, swell: 0.44, melt: true, card: s.4.map(|(area, wide)| scene::Card { area, radius: RADIUS * f.k, k: f.k, wide, inside: z, screen }), fall: 0.0 };
        if let Some((d, _)) = self.fields.get(&self.big).filter(|_| u < 1.0 || !to_thread) {
            let mut s = spot((mix(f.w / 2.0, x, u), mix(f.mid(8.0), y, u) - (u * std::f32::consts::PI).sin() * 26.0 * f.k, mix(f.big(), k, u), between(self.tint, color, u), card), 0.97 * gone * (1.0 - fall), u);
            (s.fall, s.melt) = (fall, !hour);
            s.swell = if hour && !self.home { 0.56 } else { 0.44 } * beat;
            d.paint(cv, &s);
        }
        let a = if self.home { unit((u - 0.75) / 0.25) } else if self.still { 1.0 } else { unit(((self.clock - self.moved - 0.52) / 0.32) as f32) };
        if a > 0.0 && (self.home || u > 0.97) && (self.up || self.home) {
            for w in self.row() {
                if w == self.big {
                    continue;
                }
                let (Some(s), Some((d, _))) = (self.seen(&w), self.fields.get(&w)) else { continue };
                let mut s = spot(self.place(&w, &s), 0.97 * a, 1.0);
                (s.melt, s.swell) = (w != Who::Hour, if w == Who::Hour { 0.56 } else { 0.44 });
                d.paint(cv, &s);
            }
        }
    }

    /// What is behind everything, kept while it stays the same.
    fn paint_dark(&mut self, cv: &mut Canvas, u: f32) {
        if u > 0.0 || !self.calm {
            self.dusk = None;
            cv.fill(self.look.ground());
            return self.paint_tint(cv, u);
        }
        let t = self.tint.to_color_u8();
        let key = [t.red(), t.green(), t.blue()];
        let s = cv.scale();
        let (w, h) = ((self.f.w * s).round() as u32, (self.f.h * s).round() as u32);
        if self.dusk.as_ref().is_none_or(|d| d.0 != self.look || d.1 != key || (d.2.width(), d.2.height()) != (w, h)) {
            self.dusk = Pixmap::new(w, h).map(|mut pm| {
                let mut on = Canvas::scaled(pm.as_mut(), 0, 0, self.f.w as u32, self.f.h as u32, s);
                on.fill(self.look.ground());
                self.paint_tint(&mut on, 0.0);
                (self.look, key, pm)
            });
        }
        let Some((_, _, pm)) = &self.dusk else { return cv.fill(self.look.ground()) };
        let (ox, oy) = cv.origin();
        let (cw, ch) = (cv.raw_width() as usize, cv.raw_height() as usize);
        if ox < 0 || oy < 0 || ox as usize + cw > w as usize || oy as usize + ch > h as usize {
            cv.fill(self.look.ground());
            return self.paint_tint(cv, u);
        }
        let (from, to) = (pm.data(), cv.data_mut());
        for (j, row) in to.chunks_exact_mut(cw * 4).enumerate() {
            let p = ((oy as usize + j) * w as usize + ox as usize) * 4;
            row.copy_from_slice(&from[p..p + cw * 4]);
        }
    }

    /// The light of the thing that has the screen, on the dark behind it.
    fn paint_tint(&self, cv: &mut Canvas, u: f32) {
        let strong = 0.13 * (1.0 - u);
        if strong < 0.004 {
            return;
        }
        let s = cv.scale();
        let (ox, oy) = cv.origin();
        let (w, h) = (cv.raw_width() as usize, cv.raw_height() as usize);
        let (cx, cy) = (self.f.w / 2.0 * s - ox as f32, self.f.mid(240.0) * s - oy as f32);
        let r = 470.0 * self.f.k * s;
        let ground = self.look.ground().to_color_u8();
        // How far from the middle, in 256 parts: what each is mixed to is worked out once.
        let part = |g: u8, c: f32, a: f32| ((f32::from(g) + (c * 255.0 - f32::from(g)) * a) * 256.0) as u64;
        // Red, green and blue in sixteen bits each, so that one sum does for the three.
        let to: [u64; 256] = std::array::from_fn(|i| {
            let a = strong * (1.0 - i as f32 / 256.0);
            part(ground.red(), self.tint.red(), a) | part(ground.green(), self.tint.green(), a) << 16 | part(ground.blue(), self.tint.blue(), a) << 32
        });
        let (y0, y1) = ((cy - r).max(0.0) as usize, ((cy + r).max(0.0) as usize).min(h));
        let data = cv.data_mut();
        for y in y0..y1 {
            let dy = y as f32 - cy;
            let half = (r * r - dy * dy).max(0.0).sqrt();
            let (x0, x1) = ((cx - half).max(0.0) as usize, ((cx + half).max(0.0) as usize).min(w));
            // The square root every eight pixels: it hardly changes in between.
            let away = |x: usize| ((x as f32 - cx).hypot(dy) / r * 65_536.0).min(65_535.0) as i32;
            let mut a = away(x0);
            let mut noise = (y as u32 * 7919 + x0 as u32).wrapping_mul(2_654_435_761);
            for (n, px) in data[(y * w + x0) * 4..(y * w + x1.max(x0)) * 4].chunks_mut(32).enumerate() {
                let b = away(x0 + n * 8 + 8);
                let near = [to[(a >> 8) as usize & 255], to[((a + b) / 2 >> 8) as usize & 255]];
                for i in 0..px.len() / 4 {
                    // Less than a level of noise, or a slow fade shows rings.
                    let v = near[i / 4] + u64::from(noise >> 24) * 0x1_0001_0001;
                    noise = noise.wrapping_add(2_654_435_761);
                    let c = [(v >> 8) as u8, (v >> 24) as u8, (v >> 40) as u8, 255];
                    px[i * 4..i * 4 + 4].copy_from_slice(&c);
                }
                a = b;
            }
        }
    }

    /// Draws a card where it is not drawn yet, or not as it is now; says whether it did.
    fn draw_card(&mut self, i: usize, scale: f32, text: &mut Text, feeds: Option<&mut Feeds>) -> bool {
        let (c, k) = (&self.cards[i], self.f.k);
        if !c.stale && c.pm.is_some() {
            return false;
        }
        let Some(o) = self.thing(c.part, &c.key) else { return false };
        let Some((pm, taps)) = draw(o, (c.area.2 / k, c.area.3 / k), scale * k, self.look, feeds, text) else { return false };
        let c = &mut self.cards[i];
        (c.pm, c.taps, c.stale) = (Some(Rc::new(pm)), taps, false);
        true
    }

    /// The middle of a card and its size, `p` of the way: born from the thread, under the middle.
    fn flown(&self, c: &Card, p: f32) -> ((f32, f32), f32) {
        let (mx, my) = (c.area.0 + c.area.2 / 2.0, c.area.1 + c.area.3 / 2.0);
        ((mix(self.f.w / 2.0, mx, p), mix(self.f.low(730.0), my, p)), mix(0.12, 1.0, p))
    }

    /// The cards on surfaces of their own, which the compositor moves, makes smaller and
    /// fades: under the dots, which are on `dots`. Says whether something changed.
    pub fn lift(&mut self, stage: &Stage, dots: &gpu::Layer, scale: f32, text: &mut Text, mut feeds: Option<&mut Feeds>) -> bool {
        let _own = theme::unscaled();
        let mut changed = false;
        self.all |= !self.lifted;
        self.lifted = true;
        for i in 0..self.cards.len() {
            let (p, a) = self.spread(&self.cards[i]);
            if a <= 0.004 {
                if let Some((s, ..)) = &mut self.cards[i].sprite {
                    s.hide();
                    changed |= s.commit();
                }
                if !self.cards[i].on {
                    (self.cards[i].pm, self.cards[i].sprite) = (None, None);
                }
                continue;
            }
            let new = self.draw_card(i, scale, text, feeds.as_deref_mut());
            let bright = self.over == Some(i);
            let (at, z) = self.flown(&self.cards[i], p);
            let c = &mut self.cards[i];
            let Some(pm) = c.pm.clone() else { continue };
            if c.sprite.is_none() {
                let Some(mut s) = stage.sprite() else { continue };
                s.under(dots.surface());
                c.sprite = Some((s, None, false));
            }
            let Some((s, on, lit)) = &mut c.sprite else { continue };
            if new || on.is_none() || *lit != bright {
                let Some(mut p) = stage.picture(pm.width(), pm.height()) else { continue };
                p.copy(&pm);
                if bright {
                    for px in p.data_mut().chunks_exact_mut(4) {
                        let v = brighter(u32::from_le_bytes([px[0], px[1], px[2], px[3]]), (BRIGHT * 256.0) as u32);
                        px.copy_from_slice(&v.to_le_bytes());
                    }
                }
                s.show(&p);
                (*on, *lit) = (Some(p), bright);
            } else if let Some(p) = on.as_ref().filter(|_| !s.shown()) {
                s.show(p);
            }
            let (w, h) = (pm.width() as f32 / scale * z, pm.height() as f32 / scale * z);
            s.place((at.0 - w / 2.0, at.1 - h / 2.0, w, h));
            s.fade(a);
            changed |= s.commit();
        }
        changed
    }

    /// They are painted with the rest again.
    pub fn drop_cards(&mut self) {
        self.all |= self.lifted;
        self.lifted = false;
        self.cards.iter_mut().for_each(|c| c.sprite = None);
    }

    fn paint_cards(&mut self, cv: &mut Canvas, text: &mut Text, mut feeds: Option<&mut Feeds>) {
        let k = self.f.k;
        for i in 0..self.cards.len() {
            let (p, a) = self.spread(&self.cards[i]);
            if a <= 0.004 {
                if !self.cards[i].on {
                    self.cards[i].pm = None;
                }
                continue;
            }
            let area = self.cards[i].area;
            if !self.lifted {
                self.draw_card(i, cv.scale(), text, feeds.as_deref_mut());
                let c = &self.cards[i];
                let Some(pm) = &c.pm else { continue };
                let bright = if self.over == Some(i) { BRIGHT } else { 1.0 };
                let (at, z) = self.flown(c, p);
                laid(cv, pm, at, z, a, bright);
            }
            let c = &self.cards[i];
            if c.on {
                if let Some(o) = self.thing(c.part, &c.key) {
                    access::add(cv, area, || access::Info::button(&format!("{}, {}", o.name, o.value)));
                    for (r, id, done) in &c.taps {
                        access::add(cv, (area.0 + r.0 * k, area.1 + r.1 * k, r.2 * k, r.3 * k), || access::Info { name: id.clone(), on: !done, ..Default::default() });
                    }
                }
            }
        }
    }

    /// The words of the board: what time it is for one, the day, and one sentence.
    fn paint_board(&self, cv: &mut Canvas, text: &mut Text) {
        let (f, k) = (self.f, self.f.k);
        let Some(p) = self.part().filter(|_| !self.home) else { return };
        let a = self.words;
        let ink = self.look.ink();
        let hour = self.written.get(&(p.hour.clone(), true)).map_or(160.0, |w| w.wide) * 0.72 * k;
        spaced(cv, text, &p.hello, f.side() + k, baseline(22.0 * k + (1.0 - a) * 12.0 * k, 47.5 * k, 38.0 * k), 38.0 * k, Weight::Regular, -0.04, fade(ink, a));
        if f.w > 700.0 * k {
            text.draw_right(cv, &p.date, f.w - f.side() - hour - 36.0 * k, baseline(42.0 * k + (1.0 - a) * 12.0 * k, 25.5 * k, 17.0 * k), 17.0 * k, Weight::Regular, fade(self.look.muted(), a));
        }
        let (size, wide) = (23.0 * k, f.w - 2.0 * f.side() - 40.0 * k);
        let s = text.fit(&p.line, size, Weight::Light, wide);
        text.draw_center(cv, &s, f.w / 2.0, baseline(f.low(662.0), 34.5 * k, size), size, Weight::Light, fade(ink, a * (1.0 - self.hush)));
        for (i, q) in self.day.parts.iter().enumerate() {
            let x = self.x_of(i as f32);
            let far = (i as f32 - self.cam).abs();
            if x < 40.0 * k || x > f.w - 40.0 * k {
                continue;
            }
            let on = i == self.m;
            let size = 14.0 * k;
            let w = if on { Weight::Medium } else { Weight::Regular };
            text.draw_center(cv, &q.name, x, baseline(f.low(763.0), 21.0 * k, size), size, w, fade(if on { ink } else { self.look.muted() }, a * unit(3.4 - far)));
            access::add(cv, (x - 60.0 * k, f.low(712.0), 120.0 * k, 78.0 * k), || access::Info::button(&q.name).on(on));
        }
    }

    /// The words under what has the whole screen, and the things of the day in a row.
    fn paint_big(&mut self, cv: &mut Canvas, text: &mut Text) {
        self.places.clear();
        self.picks.clear();
        let (f, k, a) = (self.f, self.f.k, self.words);
        let Some(s) = self.seen(&self.big).filter(|_| self.home && a > 0.0) else { return };
        let (ink, muted) = (self.look.ink(), self.look.muted());
        let drop = (1.0 - a) * 12.0 * k;
        let wide = f.w - 160.0 * k;
        let typing = self.talk.is_some_and(|t| t.typing);
        let (title, mut size) = (if typing && self.typed.is_empty() { t("lite.thread.listen").to_string() } else { s.big.clone() }, 46.0 * k);
        let thin = Weight::Light;
        while size > 24.0 * k && Spaced(&*text, -0.045).width(&title, size, thin) > wide {
            size -= 2.0 * k;
        }
        let title = text.fit(&title, size, thin, wide * 1.04);
        let w = Spaced(&*text, -0.045).width(&title, size, thin);
        let opens = s.open != Open::Nothing && !typing && self.on_words(self.pointer.0, self.pointer.1);
        let base = baseline(f.mid(470.0) + drop, 53.0 * k, size);
        let color = if typing && self.typed.is_empty() { muted } else if opens { self.tint } else { ink };
        spaced(cv, text, &title, (f.w - w) / 2.0, base, size, thin, -0.045, fade(color, a));
        if typing {
            // The place where the next word goes.
            if self.still || (self.clock % 1.1) < 0.6 {
                fill_rect(cv, (f.w + w) / 2.0 + 4.0 * k, base - size * 0.78, 2.0 * k, size * 0.95, fade(ink, a));
            }
            access::add(cv, (80.0 * k, f.mid(466.0), wide, 60.0 * k), || access::Info { role: Some(access::Role::Field), on: true, name: t("lite.thread.board.hint").into(), ..Default::default() });
        } else if s.open != Open::Nothing {
            access::add(cv, ((f.w - w) / 2.0, f.mid(466.0), w, 60.0 * k), || access::Info::button(&title));
        }
        let mut v = Vec::new();
        let small = 20.0 * k;
        let line = match self.pick.and_then(|i| self.found.get(i)) {
            Some(m) if typing => format!("{} {}", t("lite.thread.open"), crate::rows::name(m)),
            _ => s.line.clone(),
        };
        wrap_balanced(text, &line, small, thin, (760.0 * k).min(wide), &mut v);
        for (i, (from, to)) in v.iter().take(3).enumerate() {
            let part = if i == 2 && v.len() > 3 { text.fit(line[*from..].trim(), small, thin, wide) } else { line[*from..*to].trim().to_string() };
            text.draw_center(cv, &part, f.w / 2.0, baseline(f.mid(531.0) + drop + i as f32 * 30.0 * k, 30.0 * k, small), small, thin, fade(muted, a));
        }
        // What is there today, or what the words found.
        let room = ((f.w - 140.0 * k) / (112.0 * k)) as usize;
        let mut names: Vec<(String, String, bool, Option<Who>)> = Vec::new();
        if typing {
            names.extend(self.found.iter().take(room.min(6)).enumerate().map(|(i, m)| (crate::rows::name(m), if m.sub.is_empty() { m.place.clone() } else { m.sub.clone() }, self.pick == Some(i), None)));
        } else if self.talk.is_none() {
            for w in self.row().into_iter().take(room) {
                let (n, v) = match &w {
                    Who::Thing(p, k) => self.thing(*p, k).map(|o| (o.name.clone(), o.value.clone())).unwrap_or_default(),
                    _ => (t("lite.thread.now").to_string(), s_hour(self.part())),
                };
                names.push((n, v, w == self.big, Some(w)));
            }
        }
        let each = (f.w - 140.0 * k) / names.len().max(1) as f32;
        for (i, (n, v, on, who)) in names.into_iter().enumerate() {
            let r = (70.0 * k + i as f32 * each, f.mid(640.0) + drop, each, 68.0 * k);
            let over = inside(r, self.pointer.0, self.pointer.1);
            let mid = r.0 + each / 2.0;
            let (w1, c1) = if on { (Weight::Medium, ink) } else { (Weight::Regular, if over { ink } else { muted }) };
            let n1 = text.fit(&n, 17.0 * k, w1, each - 14.0 * k);
            text.draw_center(cv, &n1, mid, baseline(r.1 + 10.0 * k, 25.5 * k, 17.0 * k), 17.0 * k, w1, fade(c1, a));
            let v1 = text.fit(&v, 15.0 * k, Weight::Regular, each - 14.0 * k);
            text.draw_center(cv, &v1, mid, baseline(r.1 + 35.0 * k, 23.0 * k, 15.0 * k), 15.0 * k, Weight::Regular, fade(self.look.quiet(), a));
            access::add(cv, r, || access::Info::button(&n).on(on));
            match who {
                Some(w) => self.places.push((r, w)),
                None => self.picks.push(r),
            }
        }
    }

    /// The height of the thread.
    fn line(&self, u: f32) -> f32 {
        mix(self.f.mid(292.0), self.f.low(741.0), u)
    }

    fn lay_thread(&self, on: &mut impl Paper, u: f32) {
        let (f, k) = (self.f, self.f.k);
        let y0 = self.line(u);
        let big = 1.0 - u;
        let step = mix(8.8, 6.8, u);
        if !on.sees(0.0, y0 - 190.0 * k, f.w, 380.0 * k) {
            return;
        }
        let base = if self.look == Look::Light { hex(0x4670ce) } else { hex(0x7aa9ff) };
        let ph = if self.still { 4.0 } else { self.clock as f32 % 6283.0 };
        let age = ((self.clock - self.born) * 1000.0) as f32;
        let half_w = f.w / 2.0 / k;
        let reach = if self.still { half_w * 2.0 } else { unit((age - 60.0) / 750.0).powf(0.7) * (half_w * 2.0 + 100.0) - half_w };
        let marks = self.marks();
        let gone = self.cam * GAP;
        let off = gone.rem_euclid(step);
        let half = (half_w / step).ceil() as i32 + 1;
        let (loud, hear, lit) = (self.loud, self.hear, self.lit);
        let lamp = self.sig.as_ref().map_or(base, |s| self.tone(s.s.color));
        let tall = self.tall();
        let mut pen = on.pen(base, None);
        for q in -half..=half {
            let dx = q as f32 * step - off;
            let x = half_w + dx;
            let z = ((dx + gone) / step).round();
            let edge = unit((half_w - dx.abs() + 10.0) / 90.0 + big) * unit((reach - dx) / 60.0);
            if edge <= 0.0 {
                continue;
            }
            let (mut color, mut hot) = (base, 0.0f32);
            for (at, c, top, who) in &marks {
                let d = (dx - (at - self.cam) * GAP).abs();
                if d > 60.0 {
                    continue;
                }
                let near = self.near.as_ref() == Some(who);
                let e = (-d * d / if *top == Some(self.m) { 420.0 } else if top.is_some() { 150.0 } else { 62.0 }).exp() * u * if top.is_some() || near { 1.0 } else { 0.62 };
                if e > hot {
                    hot = e;
                    if e > 0.3 {
                        color = *c;
                    }
                }
            }
            let on = x < self.level * half_w * 2.0;
            if lit > 0.01 && on {
                color = between(color, lamp, lit);
            }
            // Under the hour it is only a breath.
            let gap = mix(1.0, 0.03 + 0.97 * unit((dx.abs() - 430.0) / 120.0), big * (1.0 - hear) * self.scene);
            let lvl = lit * if on { 0.55 } else { -0.12 } + 0.24 + 0.18 * (-dx * dx / 5200.0).exp() + hot * 0.5 + 0.22 * big;
            let heard = if self.sound.moving() {
                // The sound itself, from the middle outwards.
                let (lo, hi) = self.sound.reach(if self.sound.hers() { dx.abs() } else { half_w - dx.abs() }, step);
                (if hi > -lo { hi } else { lo }) * 14.0
            } else {
                hear * loud * (-dx * dx / 70_000.0).exp() * (9.0 * (z * 0.52 - ph * 11.0).sin() + 5.0 * (z * 0.9 + ph * 7.0).sin())
            };
            let w = 4.0 + (z * 0.42 - ph * 1.2).sin() * 1.7 * lvl * u + (z * 0.19 + ph).sin() * 1.1 * u + big * heard + big * ((z * 0.16 - ph * 0.9).sin() * 3.2 + (z * 0.07 + ph * 0.6).sin() * 2.4);
            pen.ink(color);
            for j in if tall { -14..23 } else { -5..14 } {
                let j = j as f32;
                let o = unit(1.0 - (j - w).abs() / (1.1 + lvl * 2.4)).max(hot * (1.0 - (j - 4.0).abs() / 4.6)).max(0.0);
                let ground = if (0.0..9.0).contains(&j) { 0.06 * u } else { 0.0 };
                let alpha = unit(ground + o * mix(if dx < 4.0 { 0.75 } else { 0.5 }, 0.85, big)) * edge * gap;
                if alpha > 0.01 {
                    pen.dot(x * k, y0 + (j - 4.0) * step * mix(0.86, 1.0, big) * k, mix(0.85 + o.min(1.2) * 1.5, 1.0 + o * 2.5, big) * k, alpha);
                }
            }
        }
    }

    /// The light around the place where one is.
    fn paint_glow(&mut self, cv: &mut Canvas, u: f32) {
        let Some(c) = self.part().map(|p| hex(p.color)).filter(|_| u > 0.5) else { return };
        let k = self.f.k;
        let side = (340.0 * k * cv.scale()) as u32;
        let key = c.to_color_u8();
        let key = [key.red(), key.green(), key.blue()];
        if self.glow.as_ref().is_none_or(|g| g.0 != key || g.1 != side) {
            let Some(mut pm) = Pixmap::new(side, side) else { return };
            let half = side as f32 / 2.0;
            for (i, p) in pm.data_mut().chunks_exact_mut(4).enumerate() {
                let (x, y) = ((i as u32 % side) as f32 + 0.5 - half, (i as u32 / side) as f32 + 0.5 - half);
                let a = (1.0 - x.hypot(y) / half).max(0.0) * 0.15;
                let n = ((i as u32).wrapping_mul(2_654_435_761) >> 24) as f32 / 255.0;
                p[3] = (255.0 * a + n) as u8;
                let top = p[3];
                for (v, c) in p.iter_mut().zip(key) {
                    *v = ((f32::from(c) * a + n) as u8).min(top);
                }
            }
            self.glow = Some((key, side, pm));
        }
        if let Some((_, _, pm)) = &self.glow {
            laid(cv, pm, (self.f.w / 2.0, self.line(u)), 1.0, unit(u * 2.0 - 1.0), 1.0);
        }
    }

    fn paint_peek(&self, cv: &mut Canvas, text: &mut Text) {
        let (p, f, k) = (&self.peek, self.f, self.f.k);
        let Some((_, _, _, name, line, _)) = p.last.as_ref().filter(|_| p.a > 0.01) else { return };
        let right = p.x > f.w * 0.63;
        let o = (p.wide * 3.5 * k).round() + 20.0 * k;
        let at = p.x.round();
        let room = if right { at - o - f.side() } else { f.w - f.side() - at - o };
        let (b1, b2) = (baseline(f.low(655.0), 28.75 * k, 23.0 * k), baseline(f.low(684.0), 25.5 * k, 15.0 * k));
        let (ink, muted) = (fade(self.look.ink(), p.a), fade(self.look.muted(), p.a));
        let (name, line) = (text.fit(name, 23.0 * k, Weight::Regular, room), text.fit(line, 15.0 * k, Weight::Regular, room));
        if right {
            text.draw_right(cv, &name, at - o, b1, 23.0 * k, Weight::Regular, ink);
            text.draw_right(cv, &line, at - o, b2, 15.0 * k, Weight::Regular, muted);
        } else {
            text.draw(cv, &name, at + o, b1, 23.0 * k, Weight::Regular, ink);
            text.draw(cv, &line, at + o, b2, 15.0 * k, Weight::Regular, muted);
        }
        access::add(cv, (p.x - 80.0 * k, f.low(655.0), room, 54.0 * k), || access::Info { role: Some(access::Role::Group), name: format!("{name}, {line}"), ..Default::default() });
    }
}

fn s_hour(p: Option<&Part>) -> String {
    p.map(|p| p.hour.clone()).unwrap_or_default()
}

/// Words with their letters nearer to each other, as large ones want.
#[allow(clippy::too_many_arguments)]
fn spaced(cv: &mut Canvas, text: &mut Text, s: &str, x: f32, y: f32, size: f32, w: Weight, em: f32, c: Color) {
    if c.alpha() > 0.004 {
        text.draw_spaced(cv, s, x, y, size, w, em, c);
    }
}

/// A picture around a middle, smaller or whole, `alpha` of it seen.
fn laid(cv: &mut Canvas, pm: &Pixmap, (x, y): (f32, f32), z: f32, alpha: f32, bright: f32) {
    let s = cv.scale();
    let (ox, oy) = cv.origin();
    let (sw, sh) = (pm.width() as i32, pm.height() as i32);
    let (w, h) = (sw as f32 * z, sh as f32 * z);
    let (x0, y0) = ((x * s - w / 2.0).round(), (y * s - h / 2.0).round());
    let (x0, y0) = (x0 as i32 - ox, y0 as i32 - oy);
    let (w, h) = (w.round() as i32, h.round() as i32);
    let (cw, ch) = (cv.raw_width() as i32, cv.raw_height() as i32);
    if w < 1 || h < 1 {
        return;
    }
    let (src, dst) = (pm.data(), cv.data_mut());
    let al = (alpha.clamp(0.0, 1.0) * 256.0) as u32;
    let br = (bright * 256.0) as u32;
    // Sixteen bits for the parts of a pixel.
    let (fx, fy) = ((i64::from(sw) << 16) / i64::from(w), (i64::from(sh) << 16) / i64::from(h));
    let whole = z > 0.999;
    if whole && br == 256 {
        // As it is, line by line.
        let (from, to) = ((-x0).max(0), w.min(cw - x0));
        if from >= to {
            return;
        }
        for j in (-y0).max(0)..h.min(ch - y0) {
            let (a, b) = (((j * sw + from) * 4) as usize, (((j + y0) * cw + x0 + from) * 4) as usize);
            let n = (to - from) as usize * 4;
            for (d, p) in dst[b..b + n].chunks_exact_mut(4).zip(src[a..a + n].chunks_exact(4)) {
                if p[3] == 255 && al == 256 {
                    d.copy_from_slice(p);
                } else if p[3] > 0 {
                    let back = 256 - ((u32::from(p[3]) * al + 255) >> 8).min(256);
                    for (d, c) in d[..3].iter_mut().zip(p) {
                        *d = ((u32::from(*c) * al + u32::from(*d) * back) >> 8).min(255) as u8;
                    }
                    d[3] = 255;
                }
            }
        }
        return;
    }
    let (from, to) = ((-x0).max(0), w.min(cw - x0));
    if from >= to {
        return;
    }
    // Where each column comes from: two of the picture's, and how much there is of the second.
    let split = |i: i32, f: i64, most: i32| {
        let q = i64::from(i) * f + f / 2 - 32_768;
        let n = (q >> 16) as i32;
        ((n.clamp(0, most - 1) * 4) as usize, ((n + 1).clamp(0, most - 1) * 4) as usize, ((q & 0xffff) >> 8) as u32)
    };
    let columns: Vec<_> = (from..to).map(|i| split(i, fx, sw)).collect();
    let one = |row: &[u8], x: usize| u32::from_le_bytes([row[x], row[x + 1], row[x + 2], row[x + 3]]);
    let line = |y: usize| &src[y * sw as usize..(y + 4) * sw as usize];
    for j in (-y0).max(0)..h.min(ch - y0) {
        let (ya, yb, py) = split(j, fy, sh);
        let (a, b) = (line(ya), line(yb));
        let o = (((j + y0) * cw + x0 + from) * 4) as usize;
        for (d, (l, r, qx)) in dst[o..o + columns.len() * 4].chunks_exact_mut(4).zip(&columns) {
            let px = between_px(between_px(one(a, *l), one(a, *r), *qx), between_px(one(b, *l), one(b, *r), *qx), py);
            let px = if br == 256 { px } else { brighter(px, br) };
            let back = 256 - (((px >> 24) * al + 255) >> 8).min(256);
            if back < 256 {
                let under = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
                let v = scaled_px(px, al).wrapping_add(scaled_px(under, back)) | 0xff00_0000;
                d.copy_from_slice(&v.to_le_bytes());
            }
        }
    }
}

const ODD: u32 = 0x00ff_00ff;

/// Four parts of a pixel at once, `t` out of 256 of `b`.
#[inline]
fn between_px(a: u32, b: u32, t: u32) -> u32 {
    let low = ((a & ODD) * (256 - t) + (b & ODD) * t) >> 8 & ODD;
    let high = ((a >> 8 & ODD) * (256 - t) + (b >> 8 & ODD) * t) & !ODD;
    low | high
}

#[inline]
fn scaled_px(a: u32, t: u32) -> u32 {
    ((a & ODD) * t >> 8 & ODD) | ((a >> 8 & ODD) * t & !ODD)
}

fn brighter(px: u32, br: u32) -> u32 {
    let [r, g, b, a] = px.to_le_bytes();
    let up = |c: u8| ((u32::from(c) * br) >> 8).min(a.into()) as u8;
    u32::from_le_bytes([up(r), up(g), up(b), a])
}

struct Skin {
    ground: Color,
    ink: Color,
    muted: Color,
    accent: Color,
}

fn skin(o: &Thing, look: Look) -> Skin {
    let hue = hex(o.color);
    match look {
        Look::Color if o.filled => Skin { ground: hue, ink: hex(0x15161a), muted: fade(hex(0x15161a), 0.77), accent: hex(0x15161a) },
        Look::Light => Skin { ground: Color::WHITE, ink: hex(0x17181c), muted: hex(0x5f6068), accent: oklch(0.6, 0.17, to_oklch(hue).2) },
        _ => Skin { ground: hex(if look == Look::Color { 0x1a1b20 } else { 0x16171b }), ink: hex(0xf5f4f2), muted: hex(0xa7a6a9), accent: hue },
    }
}

/// A widget without its dots, `w` by `h` of the drawing's units, `scale` pixels each, and
/// what a touch ticks on it.
#[allow(clippy::type_complexity)]
fn draw(o: &Thing, (w, h): (f32, f32), scale: f32, look: Look, feeds: Option<&mut Feeds>, text: &mut Text) -> Option<(Pixmap, Vec<(R, String, bool)>)> {
    let mut pm = Pixmap::new((w * scale).round().max(1.0) as u32, (h * scale).round().max(1.0) as u32)?;
    let s = skin(o, look);
    let paper = matches!(o.face, Face::Paper(_));
    pm.fill(if paper { hex(0xf7f5f0) } else { s.ground });
    let dev = (pm.width(), pm.height());
    let mut taps = Vec::new();
    let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, w.ceil() as u32, h.ceil() as u32, scale);
    let cv = &mut cv;
    let title = |cv: &mut Canvas, text: &mut Text, more: &str| {
        let end = if more.is_empty() { 0.0 } else { text.draw_right(cv, more, w - 20.0, baseline(16.0, 25.5, 15.0), 15.0, Weight::Regular, s.muted); text.width(more, 15.0, Weight::Regular) + 12.0 };
        text.draw_fit(cv, &o.name, 20.0, baseline(16.0, 25.5, 17.0), 17.0, Weight::Medium, s.ink, w - 40.0 - end);
    };
    // Words at the foot, over as many lines as they need.
    let low = |cv: &mut Canvas, text: &mut Text, says: &str, wide: f32| {
        let mut v = Vec::new();
        wrap(text, says, 15.0, Weight::Regular, wide, &mut v);
        let n = v.len().min(3);
        for (i, (a, b)) in v.iter().take(n).enumerate() {
            let y = h - 16.0 - (n - i) as f32 * 20.25;
            let part = if i + 1 == n { text.fit(says[*a..].trim(), 15.0, Weight::Regular, wide) } else { says[*a..*b].trim().to_string() };
            text.draw(cv, &part, 20.0, baseline(y, 20.25, 15.0), 15.0, Weight::Regular, s.muted);
        }
    };
    match &o.face {
        Face::Dots { foot, side } => {
            title(cv, text, "");
            let wide = w / h > 2.0;
            if !side.is_empty() {
                let mut v = Vec::new();
                let room = if wide { 200.0 } else { w - 40.0 };
                wrap(text, side, 15.0, Weight::Regular, room, &mut v);
                for (i, (a, b)) in v.iter().take(if wide { 3 } else { 1 }).enumerate() {
                    text.draw(cv, side[*a..*b].trim(), 20.0, baseline(47.5 + i as f32 * 20.25, 20.25, 15.0), 15.0, Weight::Regular, s.muted);
                }
            }
            low(cv, text, foot, if wide { 200.0 } else { w - 40.0 });
        }
        Face::List { rows, count } => {
            title(cv, text, count);
            for (i, (id, done, says)) in rows.iter().enumerate() {
                let y = 49.5 + i as f32 * 33.5;
                if y + 33.5 > h - 8.0 {
                    break;
                }
                let mid = y + 16.75;
                if *done { fill_circle(cv, 29.0, mid, 9.0, s.accent) } else { fill_ring(cv, (20.0, mid - 9.0, 18.0, 18.0, 9.0), (22.0, mid - 7.0, 14.0, 14.0, 7.0), s.accent) }
                text.draw_fit(cv, says, 49.0, baseline(y, 33.5, 17.0), 17.0, Weight::Regular, if *done { s.muted } else { s.ink }, w - 69.0);
                if !id.is_empty() {
                    taps.push(((8.0, y, w - 16.0, 33.5), id.clone(), !done));
                }
            }
        }
        Face::Picture { file, sub } => {
            lite_ui::canvas::tone_body(cv, (0.0, 0.0, w, h), 0.0, h, mix_ok(hex(o.color), Color::BLACK, 0.2), mix_ok(hex(o.color), Color::BLACK, 0.75));
            if let Some(p) = feeds.and_then(|f| f.picture(file, dev.0, dev.1)) {
                laid(cv, &p, (w / 2.0, h / 2.0), 1.0, 1.0, 1.0);
            }
            shade_down(cv, (0.0, h - 117.0, w, 117.0), 0.0, 0.0, Color::BLACK, 0.72, 1.0);
            text.draw_fit(cv, &o.name, 20.0, baseline(h - 63.0, 25.5, 17.0), 17.0, Weight::Medium, Color::WHITE, w - 40.0);
            text.draw_fit(cv, sub, 20.0, baseline(h - 37.5, 22.5, 15.0), 15.0, Weight::Regular, hex(0xe4e1db), w - 40.0);
        }
        Face::Paper(says) => {
            let (ink, wide) = (hex(0x1b1c20), w - 88.0);
            let mut y = 34.0;
            let mut v = Vec::new();
            wrap(text, &o.name, 29.0, Weight::Medium, wide, &mut v);
            for (a, b) in v.iter().take(2) {
                spaced(cv, text, o.name[*a..*b].trim(), 44.0, baseline(y, 33.4, 29.0), 29.0, Weight::Medium, -0.03, ink);
                y += 33.4;
            }
            y += 12.0;
            for p in says.lines().map(plain).filter(|l| !l.is_empty() && *l != o.name) {
                v.clear();
                wrap(text, &p, 16.5, Weight::Regular, wide, &mut v);
                for (a, b) in &v {
                    if y > h {
                        break;
                    }
                    text.draw(cv, p[*a..*b].trim_end(), 44.0, baseline(y, 25.6, 16.5), 16.5, Weight::Regular, ink);
                    y += 25.6;
                }
                y += 11.0;
            }
            // It goes on.
            if y > h {
                shade_down(cv, (0.0, h - 60.0, w, 60.0), 0.0, 0.0, hex(0xf7f5f0), 1.0, 1.0);
            }
        }
        Face::Words(says) => {
            title(cv, text, "");
            let mut y = 49.5;
            for l in says.lines() {
                let mut v = Vec::new();
                wrap(text, l, 17.0, Weight::Regular, w - 40.0, &mut v);
                for (a, b) in &v {
                    if y + 23.0 < h - 10.0 {
                        text.draw(cv, l[*a..*b].trim_end(), 20.0, baseline(y, 23.0, 17.0), 17.0, Weight::Regular, s.ink);
                    }
                    y += 23.0;
                }
                y += 4.0;
            }
        }
    }
    round_corners(&mut pm, RADIUS * scale);
    Some((pm, taps))
}

/// A line of a note without Markdown's marks.
fn plain(l: &str) -> String {
    let l = l.trim().trim_start_matches(['#', '>', ' ']);
    let l = l.strip_prefix("- [ ]").or(l.strip_prefix("- [x]")).map_or_else(|| l.strip_prefix("- ").or(l.strip_prefix("* ")).map_or(l.to_string(), |r| format!("• {r}")), |r| format!("•{r}"));
    l.replace("**", "").replace('`', "")
}

/// The words of an answer for the light: a title, and what else it says.
pub fn halves(s: &str) -> (String, String) {
    let s = s.replace("**", "").split_whitespace().collect::<Vec<_>>().join(" ");
    let end = s.char_indices().find(|(i, c)| matches!(c, '.' | '!' | '?' | ':' | ';') && s[i + c.len_utf8()..].starts_with(' ') && *i > 3).map(|(i, c)| i + c.len_utf8());
    let (a, b) = end.map_or((s.as_str(), ""), |e| (&s[..e], s[e..].trim()));
    let mut b = b.chars();
    let b = b.next().map(|f| f.to_uppercase().chain(b).collect()).unwrap_or_default();
    (a.trim_end_matches(['.', ':', ';']).to_string(), b)
}

/// The first figure of an answer: "9:35", "13°", "480 €".
pub fn figure(s: &str) -> String {
    let w = s.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && !"°%€$£".contains(c))).find(|w| w.chars().any(|c| c.is_ascii_digit()) && w.chars().count() <= 6);
    w.unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::day::tests::{at, full};
    use lite_ui::keys::code;

    fn light() -> (Light, Text) {
        let (raw, live) = full();
        let mut l = Light::new();
        l.set(day::build(&raw, &live, at("16:20")));
        l.resize(1140.0, 790.0);
        l.show();
        (l, Text::new())
    }

    fn run(l: &mut Light, text: &mut Text, s: f32) {
        for _ in 0..(s * 60.0) as i32 {
            l.tick(1.0 / 60.0, text);
        }
    }

    fn picture(l: &mut Light, text: &mut Text) -> Pixmap {
        let mut pm = Pixmap::new(1140, 790).unwrap();
        l.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 1140, 790), text, None);
        pm
    }

    fn lit(pm: &Pixmap, (x, y, w, h): (u32, u32, u32, u32)) -> usize {
        (y..y + h).flat_map(|y| (x..x + w).map(move |x| (x, y))).filter(|(x, y)| pm.pixel(*x, *y).is_some_and(|p| u32::from(p.red()) + u32::from(p.green()) + u32::from(p.blue()) > 300)).count()
    }

    fn key(code: u32, ch: Option<char>) -> Key {
        Key { code, ch, letter: ch, ctrl: false, shift: false, alt: false }
    }

    fn click(l: &mut Light, x: f32, y: f32) -> Option<Act> {
        l.press(BTN_LEFT, x, y);
        l.release()
    }

    #[test]
    fn it_opens_on_the_hour_and_goes_to_the_things_of_now() {
        let (mut l, mut tx) = light();
        run(&mut l, &mut tx, 0.4);
        assert_eq!(lit(&picture(&mut l, &mut tx), (300, 120, 540, 120)), 0, "the hour is written after the thread");
        run(&mut l, &mut tx, 2.5);
        let p = picture(&mut l, &mut tx);
        assert!(lit(&p, (200, 100, 740, 180)) > 8000 && lit(&p, (200, 470, 740, 60)) > 300);
        assert_eq!(click(&mut l, 570.0, 200.0), None);
        run(&mut l, &mut tx, 2.0);
        assert!(!l.home && l.up && l.cards.iter().filter(|c| c.on).count() >= 6);
        assert!(l.turned() == 1.0 && !l.busy(), "it comes to rest");
        // A thing in dots is a place, and Esc the hour.
        let c = l.cards.iter().find(|c| c.key == "weather" && c.part == 1).unwrap().area;
        click(&mut l, c.0 + 60.0, c.1 + 80.0);
        assert_eq!((l.home, &l.big), (true, &Who::Thing(1, "weather".into())));
        run(&mut l, &mut tx, 1.5);
        assert_eq!(l.key(&key(code::ENTER, None)), None);
        run(&mut l, &mut tx, 1.5);
        l.key(&key(code::ESC, None));
        assert_eq!((l.home, &l.big), (true, &Who::Hour));
    }

    #[test]
    fn at_rest_only_what_is_live_is_painted() {
        let (mut l, mut tx) = light();
        run(&mut l, &mut tx, 2.5);
        l.land();
        run(&mut l, &mut tx, 4.0);
        let areas = l.tick(0.05, &mut tx);
        let live = l.day.parts[1].things.iter().filter(|t| t.live && t.dots()).count();
        assert_eq!(areas.len(), live + 1, "{areas:?}");
        assert!(l.wake_in().is_some_and(|d| d >= Duration::from_millis(40)));
        // Nobody there: the hour comes back, then nothing moves.
        for _ in 0..(1000 * 5) {
            l.tick(0.2, &mut tx);
        }
        assert!(l.home && l.tick(0.2, &mut tx).is_empty());
        assert!(l.wake_in().is_none());
    }

    /// What is painted again is all that is not as it was, with the dots on the picture and
    /// with the dots and the cards elsewhere.
    #[test]
    fn nothing_old_stays_on_the_picture() {
        for split in [false, true] {
            let (mut l, mut tx) = light();
            l.set_split(split);
            let mut kept = picture(&mut l, &mut tx);
            let (w, h) = (kept.width() as i32, kept.height() as i32);
            for n in 0..700 {
                if n == 120 {
                    click(&mut l, 570.0, 200.0);
                } else if n == 260 || n == 520 {
                    l.tell(Signal { scene: Scene::Sun, name: "Volume".into(), line: "40%".into(), color: 0x7aa9ff, level: Some(0.4), ..Default::default() });
                } else if n == 470 {
                    l.land();
                }
                l.fresh = false;
                let areas = l.tick(1.0 / 60.0, &mut tx);
                if !l.fresh {
                    // Not yet time for the next picture.
                    continue;
                }
                let now = picture(&mut l, &mut tx);
                for r in areas {
                    let (x0, y0) = ((r.0.floor() as i32).clamp(0, w), (r.1.floor() as i32).clamp(0, h));
                    let (x1, y1) = (((r.0 + r.2).ceil() as i32).clamp(x0, w), ((r.1 + r.3).ceil() as i32).clamp(0, h));
                    for y in y0..y1 {
                        let (a, b) = (((y * w + x0) * 4) as usize, ((y * w + x1) * 4) as usize);
                        kept.data_mut()[a..b].copy_from_slice(&now.data()[a..b]);
                    }
                }
                let far = kept.data().iter().zip(now.data()).position(|(a, b)| a.abs_diff(*b) > 10);
                if let Some(i) = far {
                    panic!("split {split}, turn {n}: {}, {} is old", i as i32 / 4 % w, i as i32 / 4 / w);
                }
            }
        }
    }

    /// How long a picture takes: cargo test -p lite-thread speed -- --ignored --nocapture
    #[test]
    #[ignore]
    fn speed() {
        let (mut l, mut tx) = light();
        l.resize(1366.0, 768.0);
        let mut pm = Pixmap::new(1366, 768).unwrap();
        let time = |l: &mut Light, tx: &mut Text, name: &str, dt: f32| {
            let (mut a, mut b, mut px) = (0.0, 0.0, 0.0);
            for _ in 0..60 {
                let t = std::time::Instant::now();
                let areas = l.tick(dt, tx);
                a += t.elapsed().as_secs_f64();
                let t = std::time::Instant::now();
                for r in areas {
                    let (x, y, w, h) = (r.0 as u32, r.1 as u32, r.2 as u32, r.3 as u32);
                    let mut part = Pixmap::new(w.max(1), h.max(1)).unwrap();
                    l.paint(&mut Canvas::new(part.as_mut(), x, y, w, h), tx, None);
                    px += f64::from(w * h);
                }
                b += t.elapsed().as_secs_f64();
            }
            println!("{name}: turn {:.1} ms, paint {:.1} ms, {:.0}% of the screen", a / 0.06, b / 0.06, px / 60.0 / f64::from(1366 * 768) * 100.0);
        };
        run(&mut l, &mut tx, 4.0);
        time(&mut l, &mut tx, "hour at rest", 0.033);
        l.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 1366, 768), &mut tx, None);
        l.land();
        time(&mut l, &mut tx, "to the board", 0.0166);
        run(&mut l, &mut tx, 3.0);
        time(&mut l, &mut tx, "board at rest", 0.05);
    }

    #[test]
    fn along_the_day() {
        let (mut l, mut tx) = light();
        run(&mut l, &mut tx, 2.0);
        l.land();
        run(&mut l, &mut tx, 2.0);
        l.key(&key(code::RIGHT, None));
        assert_eq!(l.m, 2);
        l.scroll(15.0);
        run(&mut l, &mut tx, 1.0);
        assert_eq!(l.m, 3);
        click(&mut l, 20.0, 400.0);
        assert_eq!(l.m, 2);
        run(&mut l, &mut tx, 1.5);
        // A thing on the thread is seen small, and a touch makes it a place.
        let (at, k) = l.day.clumps.iter().map(|c| (c.at, c.thing.key.clone())).find(|c| (c.0 - 2.0).abs() < 2.5).unwrap();
        let x = l.x_of(at);
        l.moved(x, 741.0);
        assert_eq!(l.near, Some(Who::Clump(k.clone())));
        run(&mut l, &mut tx, 1.0);
        assert!(l.peek.a > 0.9);
        click(&mut l, x, 741.0);
        assert_eq!(l.big, Who::Clump(k));
        assert_eq!(click(&mut l, 10.0, 10.0), Some(Act::Day));
    }

    #[test]
    fn a_question_becomes_light() {
        let (mut l, mut tx) = light();
        run(&mut l, &mut tx, 2.0);
        assert_eq!(l.key(&key(0, Some('w'))), Some(Act::Find("w".into())));
        l.key(&key(0, Some('e')));
        l.found(vec![Moment { title: "Weather".into(), open: Open::Program("w".into()), ..Default::default() }], true);
        assert!(matches!(l.key(&key(code::ENTER, None)), Some(Act::Go(m)) if m.title == "Weather"));
        l.key(&key(code::LEFT, None));
        assert_eq!(l.key(&key(code::ENTER, None)), Some(Act::Ask("we".into())));
        l.asking("When does it stop raining?");
        run(&mut l, &mut tx, 0.5);
        l.answer(Answer { scene: Scene::Rain, number: "19:00".into(), color: day::SKY, title: "It stops at seven".into(), ..Default::default() });
        assert!(!l.talk.unwrap().done, "it thinks for a moment");
        run(&mut l, &mut tx, 1.0);
        assert!(l.talk.unwrap().done && !l.her.say);
        run(&mut l, &mut tx, 2.8);
        assert!(l.her.say);
        l.key(&key(code::ENTER, None));
        assert_eq!(l.big, Who::Thing(1, "weather".into()), "it goes to its widget");
        assert!(l.her.kept && l.talk.is_none());
        // What is not there falls apart.
        l.asking("Where is the receipt?");
        l.answer(Answer { none: true, title: "I did not find it".into(), ..Default::default() });
        run(&mut l, &mut tx, 4.2);
        assert!(l.talk.unwrap().gone && l.fields[&Who::Her].0.dark());
        l.key(&key(code::ESC, None));
        assert!(!l.home);
    }

    #[test]
    fn a_signal_rises_and_goes() {
        let (mut l, mut tx) = light();
        run(&mut l, &mut tx, 2.0);
        l.tell(Signal { scene: Scene::Volume(0.4), color: day::BLUE, name: "Volume 40%".into(), level: Some(0.4), ..Default::default() });
        run(&mut l, &mut tx, 2.0);
        assert!(!l.home && l.sig.is_some() && l.lit > 0.9);
        let p = picture(&mut l, &mut tx);
        assert!(lit(&p, (400, 650, 200, 60)) > 100);
        run(&mut l, &mut tx, 4.0);
        assert!(l.sig.is_none() && l.peek.a < 0.01 && l.lit < 0.01);
        l.tell(Signal { number: "3".into(), count: true, ..Default::default() });
        run(&mut l, &mut tx, 2.6);
        assert!(l.act == Some(Act::Record) && l.sig.as_ref().unwrap().s.scene == Scene::Recording);
    }

    #[test]
    fn a_signal_is_seen_after_a_long_quiet() {
        let (mut l, mut tx) = light();
        run(&mut l, &mut tx, 100.0);
        assert!(l.home);
        l.tell(Signal { scene: Scene::Volume(0.5), name: "Volume 50%".into(), level: Some(0.5), ..Default::default() });
        run(&mut l, &mut tx, 2.0);
        assert!(!l.home && l.sig.is_some() && l.peek.a > 0.9);
        run(&mut l, &mut tx, 9.0);
        assert!(l.home && l.sig.is_none());
    }

    #[test]
    fn every_screen_has_room() {
        for (w, h) in [(1366.0, 768.0), (1920.0, 1080.0), (800.0, 1280.0), (3440.0, 1440.0), (1024.0, 600.0)] {
            let (mut l, mut tx) = light();
            l.resize(w, h);
            run(&mut l, &mut tx, 2.0);
            l.land();
            run(&mut l, &mut tx, 2.0);
            for c in l.cards.iter().filter(|c| c.on) {
                let (x, y, cw, ch) = c.area;
                assert!(x >= 0.0 && y > 60.0 * l.f.k && x + cw <= w && y + ch < l.f.low(660.0) && cw > 90.0 && ch > 70.0, "{w}x{h} {:?}", c.area);
            }
            let mut pm = Pixmap::new(w as u32, h as u32).unwrap();
            l.paint(&mut Canvas::new(pm.as_mut(), 0, 0, w as u32, h as u32), &mut tx, None);
        }
    }

    #[test]
    fn the_words_of_an_answer() {
        assert_eq!(halves("The train leaves at **9:35**. Platform 4."), ("The train leaves at 9:35".into(), "Platform 4.".into()));
        assert_eq!(halves("At 9.35 from 4"), ("At 9.35 from 4".into(), String::new()));
        assert_eq!([figure("It leaves at 9:35."), figure("about 13°, dry"), figure("nothing")], ["9:35", "13°", ""]);
        assert!(settle(0.0) < 0.01 && settle(0.3) > 0.8 && settle(1.0) > 0.99);
    }
}
