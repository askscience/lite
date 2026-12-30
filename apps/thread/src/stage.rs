//! The screen of boards: the widgets of the point one is at, and under them the thread
//! of the points, on its side. No window and no buttons: the sides of the screen go one
//! point back and on, its corners go to the day and come back, what is typed and what
//! the assistant says is only text over the thread.

use std::rc::Rc;
use std::time::{Duration, Instant};

use lite_thread_core::board::{self, pack, Board, Kind, Point, What};
use lite_thread_core::sources::Sources;
use lite_ui::app::{Id, BTN_LEFT, BTN_RIGHT};
use lite_ui::canvas::{blend_device, fill_circle, fill_rrect};
use lite_ui::color::{fade, mix_ok, oklch, to_oklch};
use lite_ui::i18n::{t, tf};
use lite_ui::text::baseline;
use lite_ui::thread::{light, Sound};
use lite_ui::tiny_skia::{Color, Pixmap, PixmapPaint};
use lite_ui::{access, icon, theme, Canvas, Key, Text, Weight, R};
use serde_json::Value;

use crate::cards::{self, hex, Live, Look, Tap};
use crate::feeds::Feeds;
use crate::talks::Wait;

/// Between two dots, and between two points.
const PITCH: f32 = 6.9;
const GAP: f32 = 196.0;
/// How long an answer stays over the thread, when the board says the rest.
const SAID: Duration = Duration::from_millis(6500);
/// The pointer rests on a corner this long.
const REST: Duration = Duration::from_millis(180);
const TURN: f32 = 0.45;

/// What the stage asks the thread for.
#[derive(Debug, PartialEq)]
pub enum Act {
    /// Back to the day.
    Home,
    Ask(String),
    Answer(Box<Wait>, Value),
    Stop,
    Listen,
    Play(String),
    Open(&'static str, String),
    File(String),
    /// Keep a new point, or what changed on one.
    New(Box<Point>),
    Keep(Box<Point>),
    Look(Look),
    /// The timer of so many minutes is over.
    Over(f64),
}

/// What stands over the thread.
#[derive(Clone, Debug, PartialEq)]
enum Line {
    Mine(String),
    Hers(String),
}

struct Card {
    kind: Kind,
    nth: usize,
    /// Its place among the widgets of the board.
    at: usize,
    r: R,
    from: R,
    cells: (usize, usize),
    since: Instant,
    /// It comes in this much later.
    wait: f32,
    new: bool,
    pm: Option<Rc<Pixmap>>,
    taps: Vec<(R, Tap)>,
    stale: bool,
    /// The total that runs to the new one.
    run: Option<(f64, f64, Instant)>,
    total: f64,
}

#[derive(Clone, Copy)]
struct Timer {
    min: f64,
    left: f64,
    since: Option<Instant>,
}

impl Timer {
    fn left(&self) -> f64 {
        (self.left - self.since.map_or(0.0, |s| s.elapsed().as_secs_f64())).max(0.0)
    }
}

enum Drag {
    Press { x: f32, y: f32 },
    Along { x: f32, at: f32 },
}

/// The measures for a screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Frame {
    w: f32,
    h: f32,
    /// Screen pixels in one of the drawing's.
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

    /// The middle of the thread, and of the words over it.
    fn thread(&self) -> f32 {
        self.h - 48.0 * self.k
    }

    fn words(&self) -> f32 {
        self.h - 112.0 * self.k
    }

    fn cell(&self, (x, y, w, h): board::Place) -> R {
        let k = self.k;
        let side = if self.cols == 2 { 28.0 } else { 51.0 } * k;
        let g = 14.0 * k;
        let cw = (self.w - 2.0 * side - g * (self.cols - 1) as f32) / self.cols as f32;
        let rh = (self.h - (92.0 + 139.0) * k - g * (self.rows - 1) as f32) / self.rows as f32;
        (side + x as f32 * (cw + g), 92.0 * k + y as f32 * (rh + g), w as f32 * (cw + g) - g, h as f32 * (rh + g) - g)
    }
}

pub struct Stage {
    pub win: Option<Id>,
    open: bool,
    pub look: Look,
    pub feeds: Option<Feeds>,
    f: Frame,
    points: Vec<Point>,
    cur: i64,
    tip: i64,
    /// Where the thread stands, in points.
    pos: f32,
    /// How far each point is off the thread, how much it is the one looked at, its age.
    dots: Vec<(i64, f32, f32, Instant)>,
    cards: Vec<Card>,
    gone: Vec<(Rc<Pixmap>, R, Instant)>,
    typed: Option<String>,
    line: Option<(Line, Option<Instant>)>,
    wait: Option<Wait>,
    /// What it wants to do, whole: in place of the widgets until it is answered.
    what: String,
    /// Asked, and where from: its answer is not there yet.
    pub asked: Option<Option<i64>>,
    /// A board came for what was asked.
    built: bool,
    timer: Option<Timer>,
    playing: Option<(String, bool)>,
    day: Option<usize>,
    pointer: (f32, f32),
    over: Option<usize>,
    rest: Option<Instant>,
    drag: Option<Drag>,
    wheel: f32,
    wheeled: Instant,
    /// The way the thread lies: 0 upright as on the day, 1 on its side.
    lie: f32,
    level: f32,
    voice: Option<f32>,
    pub sound: Sound,
    waves: (f32, f32),
    blink: f32,
    pub still: bool,
    /// Where the buttons of a question are.
    answers: Vec<(R, usize)>,
    glow: Option<([u8; 4], u32, Pixmap)>,
    shown_left: f64,
    all: bool,
}

fn unit(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

fn between(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smooth(x: f32) -> f32 {
    let x = unit(x);
    x * x * (3.0 - 2.0 * x)
}

/// Quick at first, then it settles.
fn settle(x: f32) -> f32 {
    1.0 - (1.0 - unit(x)).powi(4)
}

fn inside(r: R, x: f32, y: f32) -> bool {
    x >= r.0 && y >= r.1 && x < r.0 + r.2 && y < r.1 + r.3
}

impl Stage {
    pub fn new(sources: Sources) -> Stage {
        Stage {
            win: None,
            open: false,
            look: Look::default(),
            feeds: Feeds::new(sources).ok(),
            f: Frame::default(),
            points: Vec::new(),
            cur: 0,
            tip: 0,
            pos: 0.0,
            dots: Vec::new(),
            cards: Vec::new(),
            gone: Vec::new(),
            typed: None,
            line: None,
            wait: None,
            what: String::new(),
            asked: None,
            built: false,
            timer: None,
            playing: None,
            day: None,
            pointer: (-1.0, -1.0),
            over: None,
            rest: None,
            drag: None,
            wheel: 0.0,
            wheeled: Instant::now(),
            lie: 1.0,
            level: 0.0,
            voice: None,
            sound: Sound::default(),
            waves: (2.0, 1.0),
            blink: 0.0,
            still: false,
            answers: Vec::new(),
            glow: None,
            shown_left: -1.0,
            all: true,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn dress(&mut self, l: Look) {
        self.look = l;
        self.freshen(|_| true);
    }

    /// When the timer that runs on a board is over.
    pub fn timer_ends(&self, now: i64) -> Option<i64> {
        self.timer.filter(|t| t.since.is_some()).map(|t| now + t.left() as i64)
    }

    /// There is a thread of boards to go back to.
    pub fn any(&self) -> bool {
        !self.points.is_empty()
    }

    pub fn root(&self) -> i64 {
        self.points.first().map_or(0, |p| p.root)
    }

    pub fn show(&mut self) {
        if !self.points.is_empty() && !self.open {
            self.open = true;
            self.lie = if self.still { 1.0 } else { 0.0 };
            self.cards.clear();
            self.lay();
        }
    }

    pub fn hide(&mut self) {
        self.open = false;
        self.typed = None;
        self.rest = None;
        self.drag = None;
        self.over = None;
        self.gone.clear();
        self.cards.clear();
    }

    /// A thread of boards read from the store.
    pub fn load(&mut self, points: Vec<Point>, at: i64) {
        let Some(last) = points.last().map(|p| p.id) else { return };
        if self.points.first().map(|p| p.root) != points.first().map(|p| p.root) {
            self.asked = None;
            self.day = None;
        }
        self.points = points;
        self.dots.clear();
        self.line = None;
        let at = if self.points.iter().any(|p| p.id == at) { at } else { last };
        self.tip = board::tip(&self.points, at);
        self.cur = at;
        self.pos = self.depth(at) as f32;
        self.lay();
    }

    pub fn now(&self) -> Option<&Point> {
        self.point(self.cur)
    }

    fn point(&self, id: i64) -> Option<&Point> {
        self.points.iter().find(|p| p.id == id)
    }

    fn path(&self) -> Vec<i64> {
        board::path(&self.points, self.tip)
    }

    fn depth(&self, id: i64) -> usize {
        board::path(&self.points, id).len().saturating_sub(1)
    }

    /// The chat a question from here goes on in: only from its last point, or what
    /// was said after would be told too.
    pub fn chat(&self) -> String {
        let Some(p) = self.now() else { return String::new() };
        let last = self.points.iter().filter(|o| o.chat == p.chat).map(|o| o.id).max();
        if last == Some(p.id) || p.state.contains_key("hand") && self.points.iter().all(|o| o.chat != p.chat || o.id <= p.id) { p.chat.clone() } else { String::new() }
    }

    // What the assistant does.

    /// Something was asked from here.
    pub fn asking(&mut self, words: &str) {
        self.asked = Some(self.now().map(|p| p.id));
        self.built = false;
        self.typed = None;
        self.wait = None;
        self.what.clear();
        self.line = Some((Line::Mine(words.into()), None));
        self.all = true;
    }

    /// The assistant built a board: a new point after the one it was asked from.
    pub fn built(&mut self, board: Board, name: &str, chat: &str, ask: &str, at: i64) -> Point {
        let up = self.asked.unwrap_or(None).filter(|u| self.point(*u).is_some());
        if self.built {
            // It thought again: the same point, better.
            if let Some(p) = self.points.iter_mut().find(|p| p.id == self.cur) {
                p.board = board;
                let p = p.clone();
                self.lay();
                return p;
            }
        }
        if up.is_none() {
            self.points.clear();
            self.dots.clear();
        }
        let name = if name.trim().is_empty() { short(ask) } else { name.trim().chars().take(40).collect() };
        self.built = true;
        self.add(board, name, String::new(), chat, false, up, at)
    }

    #[allow(clippy::too_many_arguments)]
    fn add(&mut self, board: Board, name: String, said: String, chat: &str, words: bool, up: Option<i64>, at: i64) -> Point {
        let id = chrono::Local::now().timestamp_millis().max(self.points.iter().map(|p| p.id).max().unwrap_or(0) + 1);
        let state = up.and_then(|u| self.point(u)).map(|p| p.state.clone()).unwrap_or_default();
        let mut p = Point { id, root: self.points.first().map_or(id, |p| p.root), up, lane: board::lane(&self.points, up), chat: chat.into(), turn: 0, name, said, words, board, state, at };
        p.state.remove("hand");
        self.points.push(p.clone());
        self.cur = id;
        self.tip = id;
        if !words {
            self.day = None;
        }
        if up.is_none() {
            self.pos = 0.0;
        }
        self.lay();
        p
    }

    /// What it says while it answers.
    pub fn saying(&mut self, words: &str) {
        if self.asked.is_some() && !words.trim().is_empty() {
            self.line = Some((Line::Hers(plain(words)), None));
            self.all = true;
        }
    }

    /// The answer is there. A point made of words alone, or the one its words go with.
    pub fn answered(&mut self, words: &str, chat: &str, ask: &str, at: i64) -> Option<Act> {
        let from = self.asked.take()?;
        self.wait = None;
        self.what.clear();
        self.all = true;
        let words = plain(words);
        if self.built {
            self.built = false;
            let p = self.points.iter_mut().find(|p| p.id == self.cur)?;
            p.said = words;
            if !chat.is_empty() {
                p.chat = chat.into();
            }
            let p = p.clone();
            self.tell();
            return Some(Act::Keep(Box::new(p)));
        }
        if words.is_empty() {
            self.line = None;
            return None;
        }
        let up = from.and_then(|f| self.point(f))?.clone();
        let p = self.add(up.board, short(ask), words, chat, true, Some(up.id), at);
        self.tell();
        Some(Act::New(Box::new(p)))
    }

    /// It could not be asked.
    pub fn refused(&mut self, why: &str) {
        self.asked = None;
        self.line = Some((Line::Hers(why.into()), Some(Instant::now())));
        self.all = true;
    }

    /// It waits for the user.
    pub fn waits(&mut self, w: Option<Wait>, what: String) {
        if self.wait != w {
            self.wait = w;
            self.what = what;
            self.all = true;
        }
    }

    /// The point's own sentence, for a while when the board says the rest.
    fn tell(&mut self) {
        self.line = self.now().filter(|p| !p.said.is_empty()).map(|p| (Line::Hers(p.said.clone()), (!p.words).then(Instant::now)));
        self.all = true;
    }

    pub fn hear(&mut self, level: Option<f32>, words: Option<String>) {
        self.voice = level;
        if let Some(w) = words {
            self.typed = Some(w);
        }
        self.all = true;
    }

    pub fn plays(&mut self, what: Option<(String, bool)>) {
        if self.playing != what {
            self.playing = what;
            self.freshen(|k| k == Kind::Music);
        }
    }

    // What the hand does.

    fn go(&mut self, id: i64) {
        if !self.path().contains(&id) {
            self.tip = board::tip(&self.points, id);
        }
        if self.cur != id {
            self.cur = id;
            self.day = None;
            self.lay();
        }
        self.tell();
    }

    /// A step along the thread; back from its first point is the day.
    fn step(&mut self, by: i32, home: bool) -> Option<Act> {
        let p = self.path();
        let i = p.iter().position(|i| *i == self.cur)? as i32 + by;
        if i < 0 {
            return home.then_some(Act::Home);
        }
        if let Some(id) = p.get(i as usize) {
            self.go(*id);
        }
        None
    }

    fn remove(&mut self, i: usize) -> Option<Act> {
        let p = self.now()?.clone();
        let board = p.board.without(i)?;
        self.line = None;
        if p.state.contains_key("hand") {
            let q = self.points.iter_mut().find(|q| q.id == p.id)?;
            q.board = board;
            let q = q.clone();
            self.lay();
            return Some(Act::Keep(Box::new(q)));
        }
        let name = tf("lite.thread.board.without", &[("what", &p.board.show[i].title)]);
        let mut n = self.add(board, name, String::new(), &p.chat, false, Some(p.id), chrono::Local::now().timestamp());
        n.state.insert("hand".into(), true.into());
        if let Some(q) = self.points.iter_mut().find(|q| q.id == n.id) {
            q.state = n.state.clone();
        }
        Some(Act::New(Box::new(n)))
    }

    fn tap(&mut self, tap: Tap) -> Option<Act> {
        match tap {
            Tap::Day(d) => {
                self.day = if self.day == Some(d) { None } else { Some(d) };
                self.freshen(|k| matches!(k, Kind::Days | Kind::Map));
            }
            Tap::Tick(what, on) => {
                let p = self.points.iter_mut().find(|p| p.id == self.cur)?;
                let ticks = p.state.entry("tick").or_insert_with(|| serde_json::json!({}));
                ticks[what.as_str()] = on.into();
                let p = p.clone();
                self.freshen(|k| k == Kind::Todo);
                return Some(Act::Keep(Box::new(p)));
            }
            Tap::Item(list, id, done) => {
                self.feeds.as_mut()?.tick(&list, &id, done);
                self.freshen(|k| k == Kind::Todo);
            }
            Tap::Timer(min) => {
                let t = self.timer.get_or_insert(Timer { min, left: min * 60.0, since: None });
                if t.min != min || t.left() <= 0.0 {
                    *t = Timer { min, left: min * 60.0, since: None };
                }
                t.left = t.left();
                t.since = if t.since.is_some() { None } else { Some(Instant::now()) };
                self.freshen(|k| k == Kind::Timer);
            }
            Tap::Play(s) => return Some(Act::Play(s)),
            Tap::Photo(id) => return Some(Act::Open("lite-photos", format!("open {id}"))),
            Tap::File(f) => return Some(Act::File(f)),
        }
        None
    }

    fn sides(&self) -> f32 {
        48.0 * self.f.k
    }

    /// -1 for a corner on the left, 1 on the right.
    fn corner(&self, x: f32, y: f32) -> i32 {
        let c = 52.0 * self.f.k;
        if y > c && y < self.f.h - c || x < 0.0 {
            0
        } else if x < c {
            -1
        } else {
            (x > self.f.w - c) as i32
        }
    }

    /// The point near a place on the thread.
    fn near(&self, x: f32, y: f32) -> Option<i64> {
        let k = self.f.k;
        self.points.iter().map(|p| (((self.x_of(p.id) - x) * 0.7).hypot((self.f.thread() + self.off(p.id) * k - y) * 1.3), p.id)).filter(|d| d.0 < 52.0 * k).min_by(|a, b| a.0.total_cmp(&b.0)).map(|d| d.1)
    }

    fn x_of(&self, id: i64) -> f32 {
        self.f.w / 2.0 + (self.depth(id) as f32 - self.pos) * GAP * self.f.k
    }

    fn off(&self, id: i64) -> f32 {
        self.dots.iter().find(|d| d.0 == id).map_or(0.0, |d| d.1)
    }

    pub fn moved(&mut self, x: f32, y: f32) {
        let was = (self.over, self.corner(self.pointer.0, self.pointer.1), self.pointer.0 < self.sides(), self.pointer.0 > self.f.w - self.sides());
        self.pointer = (x, y);
        match &mut self.drag {
            Some(Drag::Press { x: px, y: py }) => {
                let (dx, dy) = (x - *px, y - *py);
                if dx.abs() > 9.0 && dx.abs() > dy.abs() {
                    self.drag = Some(Drag::Along { x: *px, at: self.pos });
                }
            }
            Some(Drag::Along { x: from, at }) => {
                let p = board::path(&self.points, self.tip);
                self.pos = (*at - (x - *from) / (GAP * self.f.k)).clamp(0.0, (p.len() - 1) as f32);
                let id = p[self.pos.round() as usize];
                if id != self.cur {
                    self.go(id);
                }
            }
            None => {}
        }
        self.over = if self.drag.is_none() { self.cards.iter().position(|c| inside(c.r, x, y)) } else { None };
        let c = self.corner(x, y);
        if c == 0 || self.drag.is_some() {
            self.rest = None;
        } else if self.rest.is_none() || was.1 != c {
            self.rest = Some(Instant::now());
        }
        if was != (self.over, c, x < self.sides(), x > self.f.w - self.sides()) {
            self.all = true;
        }
    }

    pub fn press(&mut self, button: u32, x: f32, y: f32) -> Option<Act> {
        self.moved(x, y);
        self.rest = None;
        if button == BTN_RIGHT {
            let l = self.look.next();
            self.line = Some((Line::Hers(l.name().into()), Some(Instant::now())));
            return Some(Act::Look(l));
        }
        if button == BTN_LEFT {
            self.drag = Some(Drag::Press { x, y });
        }
        None
    }

    pub fn release(&mut self) -> Option<Act> {
        let Some(Drag::Press { x, y }) = self.drag.take() else { return None };
        if let Some((_, i)) = self.answers.iter().find(|a| inside(a.0, x, y)) {
            let w = self.wait.take()?;
            self.what.clear();
            let v = w.buttons.get(*i)?.1.clone();
            self.all = true;
            return Some(Act::Answer(Box::new(w), v));
        }
        match self.corner(x, y) {
            -1 => return Some(Act::Home),
            1 => return None,
            _ => {}
        }
        if x < self.sides() || x > self.f.w - self.sides() {
            return self.step(if x < self.sides() { -1 } else { 1 }, true);
        }
        if let Some(c) = self.cards.iter().find(|c| self.what.is_empty() && inside(c.r, x, y)) {
            let k = self.f.k;
            let (ux, uy) = ((x - c.r.0) / k, (y - c.r.1) / k);
            if self.now().is_some_and(|p| p.board.show.len() > 1) && inside((c.r.2 / k - 44.0, 6.0, 38.0, 38.0), ux, uy) {
                let at = c.at;
                return self.remove(at);
            }
            let tap = c.taps.iter().find(|t| inside(t.0, ux, uy)).map(|t| t.1.clone())?;
            return self.tap(tap);
        }
        if y > self.f.thread() - 40.0 * self.f.k {
            if let Some(id) = self.near(x, y) {
                self.go(id);
            }
        } else if y > self.f.words() - 22.0 * self.f.k {
            return Some(Act::Listen);
        }
        None
    }

    pub fn scroll(&mut self, dy: f32) {
        if self.wheeled.elapsed() > Duration::from_millis(220) {
            self.wheel = 0.0;
        }
        self.wheeled = Instant::now();
        self.wheel += dy;
        // One notch of a wheel (15) is one point; a touchpad comes in small bits.
        if self.wheel.abs() >= 60.0 || dy.abs() >= 14.0 {
            self.step(self.wheel.signum() as i32, false);
            self.wheel = 0.0;
        }
    }

    pub fn paste(&mut self, s: &str) {
        let words = s.split_whitespace().collect::<Vec<_>>().join(" ");
        self.typed.get_or_insert_with(String::new).push_str(&words.chars().take(2000).collect::<String>());
        self.all = true;
    }

    pub fn key(&mut self, k: &Key) -> Option<Act> {
        use lite_ui::keys::code;
        self.all = true;
        match k.code {
            code::ESC if self.typed.is_some() || self.voice.is_some() || self.sound.moving() => self.typed = None,
            code::ESC if self.asked.is_some() => return Some(Act::Stop),
            code::ESC => return Some(Act::Home),
            code::ENTER => {
                let s = self.typed.take().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())?;
                if let Some(l) = Look::ALL.into_iter().find(|l| l.name().eq_ignore_ascii_case(&s)) {
                    return Some(Act::Look(l));
                }
                if let Some(w) = self.wait.take() {
                    let own = w.buttons.iter().find(|b| b.0.eq_ignore_ascii_case(&s)).map(|b| b.1.clone());
                    return Some(Act::Answer(Box::new(w), own.unwrap_or_else(|| serde_json::json!({ "choice": "text", "text": s }))));
                }
                return Some(Act::Ask(s));
            }
            code::BACKSPACE => {
                if let Some(q) = &mut self.typed {
                    if k.ctrl {
                        let cut = q.trim_end().rfind(' ').map_or(0, |i| i + 1);
                        q.truncate(cut);
                    } else {
                        q.pop();
                    }
                    if q.is_empty() {
                        self.typed = None;
                    }
                }
            }
            code::LEFT if self.typed.is_none() => return self.step(-1, true),
            code::RIGHT if self.typed.is_none() => return self.step(1, true),
            _ => {
                let c = k.ch.filter(|c| !c.is_control() && !k.ctrl && !k.alt)?;
                let q = self.typed.get_or_insert_with(String::new);
                if q.len() < 2000 && !(q.is_empty() && c == ' ') {
                    q.push(c);
                }
                if q.is_empty() {
                    self.typed = None;
                }
            }
        }
        None
    }

    // The widgets.

    pub fn resize(&mut self, w: f32, h: f32) {
        let f = Frame::new(w, h);
        if f != self.f {
            self.f = f;
            self.cards.clear();
            self.lay();
        }
    }

    /// Draws again the widgets of some kinds.
    fn freshen(&mut self, which: impl Fn(Kind) -> bool) {
        self.cards.iter_mut().filter(|c| which(c.kind)).for_each(|c| c.stale = true);
        self.all = true;
    }

    /// The board of the point one is at takes its place: what stays moves, the rest comes and goes.
    fn lay(&mut self) {
        self.all = true;
        if !self.open || self.f.w < 1.0 {
            return;
        }
        let Some(p) = self.now().cloned() else { return };
        let kinds: Vec<Kind> = p.board.show.iter().map(|w| w.kind).collect();
        let places = pack(&kinds, self.f.cols, self.f.rows);
        let now = Instant::now();
        let mut old = std::mem::take(&mut self.cards);
        for (i, (kind, nth)) in p.board.names().into_iter().enumerate() {
            let Some(at) = places[i] else { continue };
            let r = self.f.cell(at);
            let total = if let What::Money(v, _) = &p.board.show[i].what { cards::total(v) } else { 0.0 };
            let card = match old.iter().position(|c| c.kind == kind && c.nth == nth) {
                Some(j) => {
                    let c = old.remove(j);
                    let run = (kind == Kind::Money && c.total != total && !self.still).then_some((c.total, total, now)).or(c.run);
                    Card { from: self.place(&c, now), new: false, wait: 0.0, since: now, stale: true, at: i, r, cells: (at.2, at.3), run, total, ..c }
                }
                None => Card { kind, nth, at: i, r, from: (r.0, r.1 + 46.0 * self.f.k, r.2, r.3), cells: (at.2, at.3), since: now, wait: i as f32 * 0.075, new: true, pm: None, taps: Vec::new(), stale: true, run: None, total },
            };
            self.cards.push(card);
        }
        if !self.still {
            let gone: Vec<_> = old.iter().filter_map(|c| Some((c.pm.clone()?, self.place(c, now), now))).collect();
            self.gone.extend(gone);
        }
        self.over = None;
    }

    fn pace(&self, c: &Card, now: Instant) -> f32 {
        if self.still { 1.0 } else { unit((now.duration_since(c.since).as_secs_f32() - c.wait) / 0.55) }
    }

    fn place(&self, c: &Card, now: Instant) -> R {
        let u = settle(self.pace(c, now));
        (between(c.from.0, c.r.0, u), between(c.from.1, c.r.1, u), c.r.2, c.r.3)
    }

    // Time.

    /// The thread of the board has something moving.
    pub fn moving(&self) -> bool {
        self.open
            && (self.lie < 1.0
                || self.level > 0.01
                || self.asked.is_some()
                || self.voice.is_some()
                || self.sound.moving()
                || self.drag.is_some()
                || !self.gone.is_empty()
                || self.cards.iter().any(|c| self.pace(c, Instant::now()) < 1.0 || c.run.is_some())
                || self.dots.iter().any(|d| d.3.elapsed().as_secs_f32() < 0.6)
                || (self.pos - self.depth(self.cur) as f32).abs() > 0.001)
    }

    pub fn wake_in(&self) -> Option<Duration> {
        let mut v = Vec::new();
        if self.open {
            if self.moving() {
                return Some(Duration::ZERO);
            }
            v.extend(self.rest.map(|r| (r + REST).saturating_duration_since(Instant::now())));
            v.extend(self.line.as_ref().and_then(|l| l.1).map(|t| (t + SAID).saturating_duration_since(Instant::now())));
            if self.typed.is_some() && !self.still {
                v.push(Duration::from_millis(275));
            }
            if !self.still {
                // At rest the thread only breathes.
                v.push(Duration::from_millis(120));
            }
        }
        if let Some(t) = self.timer.filter(|t| t.since.is_some()) {
            let left = t.left();
            v.push(if self.open { Duration::from_secs_f64((left - left.ceil() + 1.0).clamp(0.02, 1.0)) } else { Duration::from_secs_f64(left + 0.01) });
        }
        v.into_iter().min()
    }

    /// Goes on by `dt` seconds: what has to be painted, and what comes of it.
    pub fn tick(&mut self, dt: f32) -> (Option<R>, Option<Act>) {
        let mut act = None;
        if let Some(t) = self.timer.filter(|t| t.since.is_some()) {
            let left = t.left();
            if left <= 0.0 {
                self.timer = Some(Timer { left: t.min * 60.0, since: None, ..t });
                act = Some(Act::Over(t.min));
                self.freshen(|k| k == Kind::Timer);
            } else if self.shown_left != left.ceil() {
                self.shown_left = left.ceil();
                self.freshen(|k| k == Kind::Timer);
            }
        }
        if !self.open {
            return (None, act);
        }
        let dt = dt.min(0.1);
        let ease = |x: f32, to: f32, r: f32| if self.still || (to - x).abs() < 0.001 { to } else { x + (to - x) * (1.0 - (1.0 - r).powf(dt * 60.0)) };
        let busy = self.asked.is_some() && self.wait.is_none() || self.typed.is_some();
        self.sound.tick(dt);
        // The sound itself moves the dots; only a level, where that is all there is.
        let loud = self.voice.filter(|_| !self.sound.moving()).map(|v| 0.6 + v);
        self.level = ease(self.level, loud.unwrap_or(if busy { 1.0 } else { 0.0 }), 0.08);
        if !self.still {
            self.waves.0 += dt * (1.1 + self.level * 4.0);
            self.waves.1 += dt * (0.7 + self.level * 2.0);
        }
        self.blink += dt;
        let now = Instant::now();
        if self.lie < 1.0 {
            self.lie = (self.lie + dt / TURN).min(1.0);
            self.all = true;
        }
        let path = self.path();
        if !matches!(self.drag, Some(Drag::Along { .. })) {
            self.pos = ease(self.pos, self.depth(self.cur) as f32, 0.16);
        }
        let lanes: Vec<i64> = {
            let mut v: Vec<i64> = self.points.iter().filter(|p| !path.contains(&p.id)).map(|p| p.lane).collect();
            v.dedup();
            v
        };
        for p in &self.points {
            let to = if path.contains(&p.id) { 0.0 } else { -34.0 - 17.0 * (lanes.iter().position(|l| *l == p.lane).unwrap_or(0).min(1) as f32) };
            let on = (p.id == self.cur) as i32 as f32;
            match self.dots.iter_mut().find(|d| d.0 == p.id) {
                Some(d) => (d.1, d.2) = (ease(d.1, to, 0.14), ease(d.2, on, 0.14)),
                None => self.dots.push((p.id, to, on, now)),
            }
        }
        if self.line.as_ref().is_some_and(|l| l.1.is_some_and(|t| t.elapsed() >= SAID)) {
            self.line = None;
            self.all = true;
        }
        if self.rest.is_some_and(|r| r.elapsed() >= REST) {
            self.rest = None;
            if self.corner(self.pointer.0, self.pointer.1) < 0 {
                act = act.or(Some(Act::Home));
            }
        }
        let n = self.gone.len();
        self.gone.retain(|g| g.2.elapsed().as_secs_f32() < 0.4);
        for c in &mut self.cards {
            if c.run.is_some() {
                c.stale = true;
                if c.run.is_some_and(|r| r.2.elapsed().as_secs_f32() >= 0.7) {
                    c.run = None;
                }
            }
        }
        let cards = n > 0 || self.cards.iter().any(|c| c.stale || self.pace(c, now - Duration::from_millis(60)) < 1.0);
        if std::mem::take(&mut self.all) || cards {
            return (Some((0.0, 0.0, self.f.w, self.f.h)), act);
        }
        let top = self.f.words() - 24.0 * self.f.k;
        (Some((0.0, top, self.f.w, self.f.h - top)), act)
    }

    /// The apps' files changed.
    pub fn reread(&mut self) {
        if let Some(f) = &mut self.feeds {
            f.stale();
            self.freshen(|k| matches!(k, Kind::Todo | Kind::Photos));
        }
    }

    /// Something the widgets show came.
    pub fn fed(&mut self) {
        if self.feeds.as_mut().is_some_and(Feeds::take) {
            self.freshen(|_| true);
        }
    }

    // Drawing.

    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text) {
        let _own = theme::unscaled();
        let (f, now) = (self.f, Instant::now());
        cv.fill(self.look.ground());
        let Some(p) = self.now().cloned() else { return };
        let k = f.k;
        self.paint_glow(cv);
        let come = settle(self.lie);
        if cv.visible(0.0, 0.0, f.w, 90.0 * k) {
            let size = 38.0 * k;
            let side = f.cell((0, 0, 1, 1)).0;
            let (title, wide) = (&p.board.title, f.w - 2.0 * side);
            let z = (size * wide / text.width(title, size, Weight::Regular).max(1.0)).clamp(size * 0.6, size);
            text.draw_fit(cv, title, side, baseline(24.0 * k + (1.0 - come) * 20.0 * k, 47.0 * k, z), z, Weight::Regular, fade(self.look.ink(), come), wide);
        }
        for (pm, r, since) in &self.gone {
            let u = unit(since.elapsed().as_secs_f32() / 0.4);
            put(cv, pm, (r.0, r.1 + 46.0 * k * settle(u)), 1.0 - u);
        }
        if self.what.is_empty() {
            for i in 0..self.cards.len() {
                self.paint_card(cv, text, &p, i, now);
            }
        } else {
            self.paint_what(cv, text);
        }
        self.paint_sides(cv);
        self.paint_dots(cv, &p);
        self.paint_names(cv, text);
        self.paint_words(cv, text);
    }

    fn paint_what(&self, cv: &mut Canvas, text: &mut Text) {
        let (f, k) = (self.f, self.f.k);
        let wide = (f.w * 0.8).min(900.0 * k);
        let (size, step) = (19.0 * k, 28.0 * k);
        let mut v = Vec::new();
        text.wrap(&self.what, size, Weight::Light, wide, &mut v);
        let wide = v.iter().map(|(a, b)| text.width(self.what[*a..*b].trim_end(), size, Weight::Light)).fold(0.0, f32::max);
        let (top, low) = (90.0 * k, f.words() - 34.0 * k);
        let y = (low - v.len() as f32 * step).max(top);
        for (i, (a, b)) in v.iter().enumerate() {
            text.draw(cv, self.what[*a..*b].trim_end(), (f.w - wide) / 2.0, baseline(y + i as f32 * step, step, size), size, Weight::Light, self.look.ink());
        }
        access::add(cv, ((f.w - wide) / 2.0, y, wide, low - y), || access::Info { role: Some(access::Role::Group), name: self.what.clone(), ..Default::default() });
    }

    fn paint_card(&mut self, cv: &mut Canvas, text: &mut Text, p: &Point, i: usize, now: Instant) {
        let k = self.f.k;
        let r = self.place(&self.cards[i], now);
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let Some(o) = p.board.show.get(self.cards[i].at) else { return };
        if std::mem::take(&mut self.cards[i].stale) || self.cards[i].pm.is_none() {
            let (Some(feeds), timer) = (self.feeds.as_mut(), self.timer.map(|t| (t.min, t.left(), t.since.is_some()))) else { return };
            let total = self.cards[i].run.map(|(a, b, t)| a + (b - a) * smooth(t.elapsed().as_secs_f32() / 0.7) as f64);
            let mut live = Live { look: self.look, feeds, state: &p.state, day: self.day, timer, playing: self.playing.clone(), total };
            if let Some((pm, taps)) = cards::draw(o, (r.2 / k, r.3 / k), cv.scale() * k, k, self.cards[i].cells, &mut live, text) {
                self.cards[i].pm = Some(Rc::new(pm));
                self.cards[i].taps = taps;
            }
        }
        let c = &self.cards[i];
        let alpha = if c.new { unit(self.pace(c, now) * 1.4) } else { 1.0 };
        if let Some(pm) = &c.pm {
            put(cv, pm, (r.0, r.1), alpha);
        }
        access::add(cv, r, || access::Info { role: Some(access::Role::Group), name: o.title.clone(), ..Default::default() });
        for (t, tap) in &c.taps {
            access::add(cv, (r.0 + t.0 * k, r.1 + t.1 * k, t.2 * k, t.3 * k), || access::Info { name: named(tap), on: matches!(tap, Tap::Tick(_, false) | Tap::Item(_, _, false)), ..Default::default() });
        }
        if self.over == Some(i) && p.board.show.len() > 1 {
            let (x, y) = (r.0 + r.2 - 25.0 * k, r.1 + 25.0 * k);
            fill_circle(cv, x, y, 15.0 * k, fade(Color::BLACK, 0.8));
            icon::draw(cv, "ui/close", x, y, 13.0 * k, Color::WHITE);
        }
    }

    /// The sides and the corners light up under the pointer.
    fn paint_sides(&self, cv: &mut Canvas) {
        let (x, y) = self.pointer;
        if x < 0.0 {
            return;
        }
        let (w, h, k) = (self.f.w, self.f.h, self.f.k);
        let corner = self.corner(x, y);
        if corner < 0 {
            let cy = if y < h / 2.0 { 0.0 } else { h };
            for i in 0..12 {
                fill_circle(cv, 0.0, cy, 52.0 * k * (1.0 - i as f32 / 12.0), fade(light(), 0.055));
            }
        } else if corner == 0 && (x < self.sides() || x > w - self.sides() && self.cur != self.tip) {
            let n = 24;
            let each = self.sides() / n as f32;
            for i in 0..n {
                let left = if x < self.sides() { i as f32 * each } else { w - (i + 1) as f32 * each };
                lite_ui::canvas::fill_rect(cv, left, 0.0, each, h, fade(light(), 0.25 * (1.0 - i as f32 / n as f32)));
            }
        }
    }

    fn tone(&self, c: Color) -> Color {
        if self.look != Look::Light {
            return c;
        }
        let (l, ch, h) = to_oklch(c);
        oklch((l - 0.2).clamp(0.4, 0.62), ch, h)
    }

    /// The colour of a point: of the first thing it changed.
    fn hue(&self, p: &Point) -> (f32, Color) {
        let (much, kind) = p.below(&self.points);
        (much, kind.map_or_else(|| if self.look == Look::Light { hex(0x40434f) } else { hex(0xdbe4ff) }, |k| self.tone(hex(k.hue()))))
    }

    fn paint_glow(&mut self, cv: &mut Canvas) {
        let Some((_, c)) = self.now().map(|p| self.hue(p)) else { return };
        let k = self.f.k;
        let side = (460.0 * k * cv.scale()) as u32;
        let key = c.to_color_u8();
        let strong = if self.look == Look::Light { 0.036 } else { 0.052 };
        let key = [key.red(), key.green(), key.blue(), (strong * 1000.0) as u8];
        if self.glow.as_ref().is_none_or(|g| g.0 != key || g.1 != side) {
            let Some(mut pm) = Pixmap::new(side, side) else { return };
            let half = side as f32 / 2.0;
            for (i, p) in pm.data_mut().chunks_exact_mut(4).enumerate() {
                let (x, y) = ((i as u32 % side) as f32 + 0.5 - half, (i as u32 / side) as f32 + 0.5 - half);
                let a = (1.0 - (x * x + y * y).sqrt() / half).max(0.0) * strong;
                // Less than one level of noise: a slow fade shows no rings.
                let n = ((i as u32).wrapping_mul(2_654_435_761) >> 24) as f32 / 255.0;
                p[3] = (255.0 * a + n) as u8;
                let top = p[3];
                for (c, v) in p.iter_mut().zip([key[0], key[1], key[2]]) {
                    *c = ((f32::from(v) * a + n) as u8).min(top);
                }
            }
            self.glow = Some((key, side, pm));
        }
        if let Some((_, side, pm)) = &self.glow {
            let (x, y) = (cv.dev(self.f.w / 2.0 - 230.0 * k), cv.dev(self.f.thread() - 230.0 * k));
            blend_device(cv, pm.as_ref(), 0, 0, *side, *side, x, y);
        }
    }

    /// The thread of the day, lying down: a wave of dots, and a clump in its own colour
    /// at every point, wider where more changed.
    fn paint_dots(&self, cv: &mut Canvas, cur: &Point) {
        let k = self.f.k;
        let u = smooth(self.lie);
        // It turns from where it stands on the day.
        let o = (between(24.0 + 4.0 * PITCH, self.f.w / 2.0, u), between(self.f.h / 2.0, self.f.thread(), u));
        let a = between(std::f32::consts::FRAC_PI_2, 0.0, u);
        let turn = (o, a.cos(), a.sin());
        let path = self.path();
        let clump = |p: &Point| {
            let (much, c) = self.hue(p);
            let d = self.dots.iter().find(|d| d.0 == p.id);
            Clump { at: (self.depth(p.id) as f32 - self.pos) * GAP, color: c, grown: d.map_or(0.0, |d| if self.still { 1.0 } else { smooth(d.3.elapsed().as_secs_f32() / 0.6) }), much, on: d.map_or(0.0, |d| d.2) * 0.3 }
        };
        let half = self.f.w / 2.0 / k + 20.0;
        let mut lanes: Vec<i64> = self.points.iter().filter(|p| !path.contains(&p.id)).map(|p| p.lane).collect();
        lanes.sort_unstable();
        lanes.dedup();
        for l in lanes {
            let own: Vec<&Point> = self.points.iter().filter(|p| p.lane == l && !path.contains(&p.id)).collect();
            let (Some(first), Some(last)) = (own.first(), own.last()) else { continue };
            let from = first.up.map_or(0.0, |u| (self.depth(u) as f32 - self.pos) * GAP + 14.0);
            let (y0, y1) = (first.up.map_or(0.0, |u| self.off(u)), self.off(last.id));
            let clumps: Vec<Clump> = own.iter().map(|p| clump(p)).collect();
            let end = (self.depth(last.id) as f32 - self.pos) * GAP + 22.0;
            self.field(cv, turn, (from.max(-half), end.min(half)), &|x| between(y0, y1, smooth((x - from) / (GAP * 0.55))), &clumps, false, light());
        }
        let clumps: Vec<Clump> = self.points.iter().filter(|p| path.contains(&p.id)).map(clump).collect();
        let offs: Vec<f32> = path.iter().map(|p| self.off(*p)).collect();
        let bend = |x: f32| {
            let d = (x / GAP + self.pos).clamp(0.0, (offs.len() - 1) as f32);
            let i = d as usize;
            between(offs[i], offs[(i + 1).min(offs.len() - 1)], smooth((d - i as f32) / 0.7))
        };
        self.field(cv, turn, (-half, half), &bend, &clumps, true, self.hue(cur).1);
    }

    #[allow(clippy::too_many_arguments)]
    fn field(&self, cv: &mut Canvas, (o, ca, sa): ((f32, f32), f32, f32), (x0, x1): (f32, f32), bend: &dyn Fn(f32) -> f32, clumps: &[Clump], main: bool, hers: Color) {
        let k = self.f.k;
        let half = self.f.w / 2.0 / k;
        let gone = self.pos * GAP;
        let (rows, thin, small, faint) = if main { (9, 1.0, 1.0, 1.0) } else { (5, 0.55, 0.72, 0.7) };
        let mid = (rows - 1) as f32 / 2.0;
        let base = self.tone(light());
        let mut z = ((x0 + gone) / PITCH).ceil();
        loop {
            let x = z * PITCH - gone;
            if x > x1 {
                break;
            }
            let e = if main { (-x * x / 5200.0).exp() } else { 0.0 };
            let edge = unit((half + 10.0 - x.abs()) / 90.0);
            let own = clumps.iter().map(|c| ((x - c.at).abs(), c)).min_by(|a, b| a.0.total_cmp(&b.0));
            let (mut more, mut hot, mut big, mut color) = (0.0, 0.0, 0.0, base);
            if let Some((d, c)) = own {
                more = c.much * c.grown * (-(d * d) / (160.0 + 620.0 * c.much)).exp();
                hot = (-(d * d) / between(26.0 + c.much * 150.0, 900.0, c.on)).exp() * c.grown;
                big = c.on;
                if hot > 0.3 {
                    color = c.color;
                }
            }
            let lv = (0.12 + self.level * 0.1 + e * 0.2).min(1.15) * thin + more * 0.8 * thin;
            let past = x < 4.0;
            let sound = if main { self.sound.reach(if self.sound.hers() { x.abs() } else { half - x.abs() }, PITCH) } else { (0.0, 0.0) };
            let calm = 1.0 - 0.8 * self.sound.height();
            let v = bend(x);
            for y in 0..rows {
                let y = y as f32;
                let wave = mid + thin * ((z * 0.42 - self.waves.0).sin() * 1.7 * lv + (z * 0.19 + self.waves.1).sin() * 1.1);
                let lit = unit(1.0 - (y - wave).abs() / (1.1 + lv * 2.4));
                let warm = hot * (1.0 - (y - mid).abs() / ((2.0 + 3.0 * f32::max(big, more * 0.9)) * thin));
                let mut on = lit.max(warm).max(0.0) * calm;
                let heard = Sound::lit(y - mid, mid + 0.4, sound).max(if main { self.sound.rest(y - mid) } else { 0.0 });
                let mut color = color;
                if heard > on {
                    on = heard;
                    color = if self.sound.hers() { hers } else { base };
                }
                if !main && on < 0.1 {
                    continue;
                }
                let down = v + (y - mid) * PITCH * if main { 1.0 } else { 0.74 };
                let alpha = unit((0.06 + on * between(if past { 0.72 + 0.18 * hot } else { 0.42 + 0.45 * hot }, 0.95, heard)) * edge * faint);
                dot(cv, o.0 + (x * ca - down * sa) * k, o.1 + (x * sa + down * ca) * k, (0.85 + on.min(1.25) * 1.55) * small * k, color, alpha);
            }
            z += 1.0;
        }
    }

    /// The names under the points, and beside the end of the other strands.
    fn paint_names(&self, cv: &mut Canvas, text: &mut Text) {
        let (k, path) = (self.f.k, self.path());
        let show = unit(self.lie * 2.0 - 1.0);
        if show <= 0.0 {
            return;
        }
        for p in &self.points {
            let x = self.x_of(p.id);
            if x < 50.0 * k || x > self.f.w - 50.0 * k {
                continue;
            }
            let on = path.contains(&p.id);
            if on {
                let size = 15.0 * k;
                let cur = p.id == self.cur;
                let w = if cur { Weight::Medium } else { Weight::Regular };
                let s = text.fit(&p.name, size, w, 170.0 * k);
                text.draw_center(cv, &s, x, baseline(self.f.thread() + 21.0 * k, 25.0 * k, size), size, w, fade(if cur { self.look.ink() } else { self.look.muted() }, show));
            } else if board::tip(&self.points, p.id) == p.id {
                let size = 14.0 * k;
                text.draw_fit(cv, &p.name, x + 36.0 * k, baseline(self.f.thread() + (self.off(p.id) - 12.0) * k, 24.0 * k, size), size, Weight::Regular, fade(self.look.muted(), show), 170.0 * k);
            }
            let r = (x - 60.0 * k, self.f.thread() - 34.0 * k, 120.0 * k, 78.0 * k);
            access::add(cv, r, || access::Info { on: p.id == self.cur, name: p.name.clone(), ..Default::default() });
        }
    }

    /// What is typed, what the assistant says, or that it listens: thin words, no box.
    fn paint_words(&mut self, cv: &mut Canvas, text: &mut Text) {
        let (k, f) = (self.f.k, self.f);
        self.answers.clear();
        let top = f.words() - 18.0 * k;
        let wide = f.w - 2.0 * 140.0f32.min(f.w * 0.08 / k) * k;
        let size = 23.0 * k;
        let base = baseline(top, 36.0 * k, size);
        let thin = Weight::Light;
        if let Some(q) = &self.typed {
            // Long words lose their start while they are typed.
            let mut s = q.as_str();
            while text.width(s, size, thin) > wide {
                let Some((i, _)) = s.char_indices().nth(1) else { break };
                s = &s[i..];
            }
            let w = text.width(s, size, thin);
            let end = text.draw(cv, s, (f.w - w) / 2.0, base, size, thin, self.look.ink());
            if self.still || self.blink % 1.1 < 0.6 {
                fill_rrect(cv, end + 2.0 * k, base - size * 0.78, 1.5 * k, size * 0.95, 0.75 * k, light());
            }
            access::add(cv, ((f.w - wide) / 2.0, top, wide, 36.0 * k), || access::Info { role: Some(access::Role::Field), on: true, name: t("lite.thread.board.hint").into(), ..Default::default() });
            return;
        }
        if let Some(w) = self.wait.clone() {
            // A question of the assistant's, its answers beside it.
            let ends: Vec<f32> = w.buttons.iter().map(|b| text.width(&b.0, size, Weight::Regular) + 34.0 * k).collect();
            let room = (wide - ends.iter().sum::<f32>()).max(120.0 * k);
            let q = text.fit(&w.text, size, thin, room);
            let all = text.width(&q, size, thin) + ends.iter().sum::<f32>();
            let mut x = text.draw(cv, &q, (f.w - all) / 2.0, base, size, thin, self.look.ink());
            for (i, (b, e)) in w.buttons.iter().zip(&ends).enumerate() {
                text.draw(cv, &b.0, x + 34.0 * k, base, size, Weight::Regular, self.tone(light()));
                let r = (x + 17.0 * k, top - 6.0 * k, *e, 46.0 * k);
                access::add(cv, r, || access::Info { name: b.0.clone(), ..Default::default() });
                self.answers.push((r, i));
                x += e;
            }
            return;
        }
        let (s, color) = match &self.line {
            Some((Line::Mine(s), _)) => (s.clone(), self.look.muted()),
            Some((Line::Hers(s), _)) => (s.clone(), self.look.ink()),
            None => (t("lite.thread.board.hint").to_string(), self.look.quiet()),
        };
        let come = unit(self.lie * 2.0 - 1.0);
        if text.width(&s, size, thin) <= wide {
            text.draw_center(cv, &s, f.w / 2.0, base, size, thin, fade(color, come));
            return;
        }
        // Too long for a line: smaller, on two, the rest is in the chat.
        let mut v = Vec::new();
        let small = 17.0 * k;
        lite_ui::text::wrap_balanced(text, &s, small, thin, wide, &mut v);
        for (i, (a, b)) in v.iter().take(2).enumerate() {
            let part = if i == 1 && v.len() > 2 { text.fit(s[*a..].trim(), small, thin, wide) } else { s[*a..*b].trim().to_string() };
            text.draw_center(cv, &part, f.w / 2.0, baseline(top - 3.0 * k + i as f32 * 21.0 * k, 21.0 * k, small), small, thin, fade(color, come));
        }
    }
}

struct Clump {
    at: f32,
    color: Color,
    grown: f32,
    much: f32,
    on: f32,
}

fn put(cv: &mut Canvas, pm: &Pixmap, (x, y): (f32, f32), alpha: f32) {
    if alpha >= 0.999 {
        blend_device(cv, pm.as_ref(), 0, 0, pm.width(), pm.height(), cv.dev(x), cv.dev(y));
    } else if alpha > 0.0 {
        cv.draw_device_pixmap(x, y, pm.as_ref(), &PixmapPaint { opacity: alpha, ..Default::default() });
    }
}

/// A dot of light, as those of the day's thread.
fn dot(cv: &mut Canvas, x: f32, y: f32, r: f32, color: Color, alpha: f32) {
    if alpha > 0.004 && cv.visible(x - r - 1.0, y - r - 1.0, 2.0 * r + 2.0, 2.0 * r + 2.0) {
        fill_circle(cv, x, y, r, fade(color, alpha));
    }
}

fn named(t: &Tap) -> String {
    match t {
        Tap::Day(d) => format!("day {}", d + 1),
        Tap::Tick(s, _) => s.clone(),
        Tap::Item(_, id, _) => id.clone(),
        Tap::Timer(m) => format!("timer {m}"),
        Tap::Play(s) => s.clone(),
        Tap::Photo(s) | Tap::File(s) => s.clone(),
    }
}

/// Whether all of what is to be allowed can be read on a board.
pub fn fits(what: &str) -> bool {
    what.lines().map(|l| 1 + l.chars().count() / 45).sum::<usize>() <= 14
}

/// The first words of a question, to name its point.
fn short(s: &str) -> String {
    let mut out = String::new();
    for w in s.split_whitespace() {
        if out.chars().count() + w.chars().count() > 22 && !out.is_empty() {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out.trim_end_matches(['?', '.', ',', '!', ':']).chars().take(40).collect()
}

/// Markdown's marks and line ends taken off: the words go on one line.
fn plain(s: &str) -> String {
    s.replace("**", "").replace('`', "").split_whitespace().filter(|w| !matches!(*w, "#" | "##" | "###" | "-" | "*" | "---")).collect::<Vec<_>>().join(" ")
}

/// The colour of a thread of boards on the day.
pub fn color_of(kind: &str) -> Option<Color> {
    board::KINDS.iter().find(|k| k.1 == kind).map(|k| mix_ok(hex(k.0.hue()), Color::WHITE, 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage() -> Stage {
        let mut s = Stage::new(Sources { data: "/nonexistent".into() });
        s.still = true;
        s.resize(1366.0, 768.0);
        s
    }

    fn board(note: &str) -> Board {
        Board::parse(&format!(r#"{{"title": "T", "show": [{{"note": "{note}", "title": "A note"}}, {{"todo": ["one", "two"], "title": "To do"}}, {{"timer": 5, "title": "Rice"}}]}}"#)).unwrap()
    }

    /// A question from here with a board for an answer.
    fn ask(s: &mut Stage, words: &str, note: &str) -> i64 {
        s.asking(words);
        let id = s.built(board(note), "", "c1", words, 1).id;
        assert!(matches!(s.answered("Done.", "c1", words, 1), Some(Act::Keep(p)) if p.said == "Done."));
        id
    }

    fn paint(s: &mut Stage) {
        let mut pm = Pixmap::new(1366, 768).unwrap();
        s.tick(0.05);
        s.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 1366, 768), &mut Text::new());
    }

    #[test]
    fn boards_words_and_strands() {
        let mut s = stage();
        let a = ask(&mut s, "Three days in Valencia, please", "a");
        s.show();
        assert_eq!(s.now().unwrap().name, "Three days in Valencia");
        let b = ask(&mut s, "Spend less", "b");
        assert_eq!((s.chat(), s.path()), ("c1".into(), vec![a, b]));
        // Only words: the board stays, the words are a point.
        s.asking("Do I need a passport?");
        assert!(matches!(s.answered("**No**, the card will do.", "c1", "Do I need a passport?", 2), Some(Act::New(p)) if p.words && p.said == "No, the card will do." && p.board == board("b")));
        let c = s.cur;
        // From an old point another strand starts, in a chat of its own.
        assert_eq!(s.step(-2, true), None);
        assert_eq!((s.cur, s.chat()), (a, String::new()));
        let d = ask(&mut s, "With the children", "d");
        assert_eq!((s.path(), s.now().unwrap().lane), (vec![a, d], 1));
        s.go(c);
        assert_eq!(s.path(), vec![a, b, c]);
        paint(&mut s);
        assert_eq!((s.step(-3, true), s.step(9, true)), (Some(Act::Home), None));
    }

    #[test]
    fn hands_on_the_widgets() {
        let mut s = stage();
        ask(&mut s, "A dinner", "a");
        s.show();
        paint(&mut s);
        let click = |s: &mut Stage, x: f32, y: f32| {
            s.press(BTN_LEFT, x, y);
            s.release()
        };
        let at = |s: &Stage, k: Kind| {
            let c = s.cards.iter().find(|c| c.kind == k).unwrap();
            let t = c.taps[0].0;
            (c.r.0 + (t.0 + 9.0) * s.f.k, c.r.1 + (t.1 + 9.0) * s.f.k)
        };
        let (x, y) = at(&s, Kind::Todo);
        assert!(matches!(click(&mut s, x, y), Some(Act::Keep(p)) if cards::ticked(&p.state, "one")));
        let (x, y) = at(&s, Kind::Timer);
        assert_eq!(click(&mut s, x, y), None);
        assert!(s.timer.unwrap().since.is_some() && s.wake_in().unwrap() <= Duration::from_secs(1));
        // A widget goes away by hand: a point, the same one for the next that goes.
        let r = s.cards[0].r;
        let k = s.f.k;
        assert!(matches!(click(&mut s, r.0 + r.2 - 25.0 * k, r.1 + 25.0 * k), Some(Act::New(p)) if p.board.show.len() == 2 && cards::ticked(&p.state, "one")));
        paint(&mut s);
        let r = s.cards[0].r;
        assert!(matches!(click(&mut s, r.0 + r.2 - 25.0 * k, r.1 + 25.0 * k), Some(Act::Keep(p)) if p.board.show.len() == 1));
        assert_eq!(s.points.len(), 2);
        // The sides, and the corners.
        assert_eq!(click(&mut s, 5.0, 400.0), None);
        assert_eq!(s.depth(s.cur), 0);
        assert_eq!(click(&mut s, 1360.0, 400.0), None);
        assert_eq!(s.depth(s.cur), 1);
        assert_eq!(click(&mut s, 3.0, 3.0), Some(Act::Home));
        click(&mut s, 5.0, 400.0);
        assert_eq!(click(&mut s, 5.0, 400.0), Some(Act::Home));
    }

    #[test]
    fn a_question_of_the_assistant() {
        let mut s = stage();
        ask(&mut s, "A dinner", "a");
        s.show();
        s.asking("Delete the old notes");
        let w = Wait { id: 3, text: "Delete 3 notes?".into(), buttons: vec![("Delete".into(), serde_json::json!({ "choice": "yes" })), ("No".into(), serde_json::json!({ "choice": "no" }))], ..Default::default() };
        assert!(fits("notes_delete\nnote_id: Old") && !fits(&"rm x\n".repeat(15)) && !fits(&"x".repeat(900)));
        s.waits(Some(w.clone()), "notes_delete\nnote_id: Old".into());
        paint(&mut s);
        // The widgets are not there to be touched meanwhile.
        s.press(BTN_LEFT, 300.0, 300.0);
        assert_eq!(s.release(), None);
        assert_eq!(s.now().unwrap().board.show.len(), 3);
        let r = s.answers[1].0;
        s.press(BTN_LEFT, r.0 + 5.0, r.1 + 5.0);
        assert_eq!(s.release(), Some(Act::Answer(Box::new(w), serde_json::json!({ "choice": "no" }))));
        // Nothing said: no point.
        assert_eq!(s.answered("", "c1", "Delete the old notes", 3), None);
        assert_eq!(s.points.len(), 1);
    }

    #[test]
    fn every_screen_has_room() {
        for (w, h) in [(1024.0, 600.0), (1366.0, 768.0), (1920.0, 1080.0), (3840.0, 2160.0), (1080.0, 1920.0), (3440.0, 1440.0)] {
            let f = Frame::new(w, h);
            let r = f.cell((f.cols - 1, f.rows - 1, 1, 1));
            assert!(r.0 + r.2 < w && r.1 + r.3 < f.words() - 18.0 * f.k && r.3 / f.k > 120.0, "{w}x{h}: {f:?} {r:?}");
        }
    }
}
