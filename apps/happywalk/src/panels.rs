//! What LiteAura's page drew round the game, with lite-ui: the window's
//! controls, the map and how the character gets about (`minimap.js`), the
//! notebook and the chat (`notebook.js`), the wardrobe (`wardrobe.js`), the
//! joystick of a touch screen (`controls.js`).
//!
//! Each part is one buffer ([`lite_ui::hosted::Hosted`]) shown over the game by
//! [`crate::glue`]. This module knows nothing of Bevy: it is told what the game
//! publishes, where the pointer is and which keys come, paints the parts that
//! changed and answers with what the player asked for ([`Act`]).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use lite_ui::button::{Button, ButtonKind, IconButton};
use lite_ui::canvas::{clipped, fill_circle, fill_rrect};
use lite_ui::color::fade;
use lite_ui::feedback::Snack;
use lite_ui::field::{FieldEvent, TextField};
use lite_ui::geom::inflate;
use lite_ui::scroll::Scroll;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{chrome, data, editorial, i18n, icon, inside, rgba, swatches, theme, widgets, Canvas, Key, Text, Weight, R};
use serde::Deserialize;

use crate::map::Map;

/// Room round a part for its shadow.
const M: f32 = 12.0;
const RADIUS: f32 = 18.0;
/// A window narrower than this is laid out as LiteAura's on a phone.
const NARROW: f32 = 640.0;
const NOTEBOOK_W: f32 = 330.0;
const WARDROBE_W: f32 = 348.0;
const CHAT_W: f32 = 560.0;
const HEAD: f32 = 40.0;
const PAD: f32 = 16.0;
const FOOT: f32 = 60.0;
const INPUT: f32 = 40.0;
pub const STICK: f32 = 116.0;
pub const KNOB: f32 = 48.0;

/// The parts, bottom to top.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Part {
    Map,
    Tools,
    Stick,
    Notebook,
    Chat,
    Wardrobe,
    Note,
    Window,
}

impl Part {
    pub const ALL: [Part; 8] = [Part::Map, Part::Tools, Part::Stick, Part::Notebook, Part::Chat, Part::Wardrobe, Part::Note, Part::Window];
}

/// What the player asked for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    Close,
    Fullscreen,
    /// Walk, or ride the character's bike or car.
    Ride(&'static str),
    OpenWardrobe,
    Sound,
    /// Walk to a suspect's door, or to the office (-1).
    Go(i32),
    Accuse(u32),
    NextCase,
    /// Send the chat field, or a suggested question.
    Send,
    Question(usize),
    Mic,
    /// Any look, from a random number.
    Random,
    /// The wardrobe is done: keep the look and the town.
    Done,
    /// The look changed.
    Look,
    /// Only the panel itself changes.
    MapSize,
    Fold,
    HideChat,
    ShowChat,
    ChatField,
    TownField,
    Suggest,
    Pick(usize, u8),
    /// Capture's page in the store.
    GetCapture,
}

// ---------- what the game publishes ----------

#[derive(Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
pub struct Progress {
    pub case: u32,
    pub solved: u32,
    pub failed: u32,
    pub money: u32,
}

#[derive(Deserialize, Clone)]
struct Suspect {
    name: String,
    role: String,
    place: String,
    talked: bool,
    distance: u32,
}

#[derive(Deserialize, Clone)]
struct Person {
    who: String,
    name: String,
    role: String,
}

#[derive(Deserialize, Clone)]
struct Line {
    from: String,
    text: String,
}

/// The case in play (`hw_case`).
#[derive(Deserialize, Clone)]
pub struct Book {
    phase: String,
    level: u32,
    notes: Vec<String>,
    suspects: Vec<Suspect>,
    pub progress: Progress,
    talking: Option<Person>,
    chat: Vec<Line>,
    thinking: bool,
    questions: Vec<String>,
    room: String,
    office: u32,
}

/// One choice of the wardrobe (`hw_look_options`).
#[derive(Deserialize)]
struct Choice {
    key: String,
    kind: String,
    optional: bool,
    names: Vec<String>,
    colours: Vec<String>,
}

fn w(key: &str) -> &'static str {
    i18n::tn("lite.happywalk", key)
}

fn panel_color(alpha: f32) -> Color {
    let mut c = theme::current().color("palette.panel");
    c.set_alpha(alpha);
    c
}

/// `text` in lines of `max`, from the baseline `y`; the baseline after them. `line` is
/// their height at the normal text size.
#[allow(clippy::too_many_arguments)]
fn wrapped(cv: &mut Canvas, text: &mut Text, s: &str, x: f32, y: f32, size: f32, weight: Weight, color: Color, max: f32, line: f32) -> f32 {
    let mut cuts = Vec::new();
    text.wrap(s, size, weight, max, &mut cuts);
    let step = theme::line(line);
    let first = y + (step - line) / 2.0;
    for (i, (a, b)) in cuts.iter().enumerate() {
        text.draw(cv, s[*a..*b].trim_end(), x, (first + i as f32 * step).round(), size, weight, color);
    }
    y + cuts.len() as f32 * step
}

/// How tall something is: painted on nothing.
fn measure(width: f32, paint: impl FnOnce(&mut Canvas) -> f32) -> f32 {
    let Some(mut pm) = Pixmap::new(1, 1) else { return 0.0 };
    // Far below everything: each drawing call sees it is outside and returns.
    paint(&mut Canvas::new(pm.as_mut(), 0, 1 << 24, width as u32 + 1, u32::MAX >> 2))
}

type Hits = Vec<(R, Act)>;

pub struct Panels {
    pub text: Text,
    /// The window's size, in logical pixels.
    win: (f32, f32),
    pub full: bool,
    pub book: Option<Book>,
    map: Option<Map>,
    ride: String,
    pub sound: bool,
    pub wardrobe: bool,
    /// The look being chosen: every field an index.
    pub look: BTreeMap<String, u8>,
    choices: Vec<Choice>,
    pub town: TextField,
    /// The chat's field: kept as long as the window, so that nothing typed is
    /// lost.
    pub chat: TextField,
    mic: bool,
    pub listening: bool,
    no_mic: bool,
    folded: bool,
    large: bool,
    minimised: bool,
    talking_to: Option<String>,
    /// A touch was seen: the joystick shows.
    pub touch: bool,
    pub knob: (f32, f32),
    notes_scroll: Scroll,
    chat_scroll: Scroll,
    wardrobe_scroll: Scroll,
    /// Heights from the last layout: notebook body, chat lines, questions,
    /// wardrobe rows.
    notes_h: f32,
    lines_h: f32,
    asks_h: f32,
    rows_h: f32,
    stale: bool,
    hits: [Hits; Part::ALL.len()],
    dirty: [bool; Part::ALL.len()],
    hover: Option<Act>,
    /// A word of the program's own (the recording), its button, and until when.
    note: Option<Note>,
}

struct Note {
    text: &'static str,
    act: Option<(Act, &'static str)>,
    until: Instant,
}

impl Panels {
    pub fn new(options: &str, look: BTreeMap<String, u8>, town: &str, sound: bool, mic: bool) -> Panels {
        let mut town = TextField::new(town);
        town.max_len = 40;
        let mut chat = TextField::new("");
        chat.max_len = 600;
        Panels {
            text: Text::new(),
            win: (0.0, 0.0),
            full: false,
            book: None,
            map: None,
            ride: "walk".into(),
            sound,
            wardrobe: false,
            look,
            choices: serde_json::from_str(options).unwrap_or_default(),
            town,
            chat,
            mic,
            listening: false,
            no_mic: false,
            folded: false,
            large: false,
            minimised: false,
            talking_to: None,
            touch: false,
            knob: (0.0, 0.0),
            notes_scroll: Scroll::default(),
            chat_scroll: Scroll::default(),
            wardrobe_scroll: Scroll::default(),
            notes_h: 0.0,
            lines_h: 0.0,
            asks_h: 0.0,
            rows_h: 0.0,
            stale: true,
            hits: Default::default(),
            dirty: [true; Part::ALL.len()],
            hover: None,
            note: None,
        }
    }

    // ---------- what changes ----------

    fn mark(&mut self, p: Part) {
        self.dirty[p as usize] = true;
    }

    pub fn mark_all(&mut self) {
        self.dirty = [true; Part::ALL.len()];
        self.stale = true;
    }

    /// Whether `p` must be painted; it is then taken as painted.
    pub fn take_dirty(&mut self, p: Part) -> bool {
        std::mem::take(&mut self.dirty[p as usize])
    }

    pub fn resize(&mut self, w: f32, h: f32) {
        if self.win == (w, h) {
            return;
        }
        // On a small window the notebook starts folded: the game comes first.
        if self.win.0 == 0.0 || (self.win.0 > NARROW) != (w > NARROW) {
            self.folded = w <= NARROW;
        }
        self.win = (w, h);
        self.mark_all();
    }

    pub fn set_book(&mut self, json: &str) {
        let Ok(book) = serde_json::from_str::<Book>(json) else { return };
        // Someone new: the chat opens again.
        let who = book.talking.as_ref().map(|p| p.who.clone());
        if who != self.talking_to {
            self.minimised = false;
            self.talking_to = who;
            if self.talking_to.is_none() {
                self.chat.focused = false;
            }
        }
        self.book = Some(book);
        self.stale = true;
        self.layout();
        // The newest line is in view.
        self.chat_scroll.jump(f32::MAX / 4.0);
        self.mark(Part::Notebook);
        self.mark(Part::Chat);
    }

    pub fn set_map(&mut self, json: &str) {
        self.map = serde_json::from_str(json).ok();
        self.mark(Part::Map);
    }

    pub fn set_ride(&mut self, ride: &str) {
        if self.ride != ride {
            self.ride = ride.to_string();
            self.mark(Part::Map);
        }
    }

    pub fn set_wardrobe(&mut self, open: bool) {
        self.wardrobe = open;
        self.town.focused = false;
        self.chat.focused = false;
        self.mark_all();
    }

    pub fn set_full(&mut self, full: bool) {
        if self.full != full {
            self.full = full;
            self.mark(Part::Window);
        }
    }

    pub fn set_sound(&mut self, on: bool) {
        self.sound = on;
        self.mark(Part::Tools);
    }

    /// Dictation began or ended.
    pub fn set_listening(&mut self, on: bool, failed: bool) {
        self.listening = on;
        self.no_mic = failed;
        self.mark(Part::Chat);
    }

    /// Says `key` for a while at the bottom, with a button for `act`.
    pub fn say(&mut self, key: &str, act: Option<(Act, &str)>) {
        let time = Duration::from_secs(if act.is_some() { 8 } else { 4 });
        self.note = Some(Note { text: w(key), act: act.map(|(a, k)| (a, w(k))), until: Instant::now() + time });
        self.mark(Part::Note);
    }

    pub fn hush(&mut self) {
        self.note = None;
    }

    /// The note's pill, in the window: over the chat, when there is one.
    fn snack(&self) -> Option<Snack> {
        let n = self.note.as_ref()?;
        let bottom = if self.chatting() { self.chat_card().1 } else { self.win.1 };
        Some(Snack::layout(&self.text, (self.win.0, bottom), n.text, n.act.map(|(_, l)| l)))
    }

    pub fn set_chat_text(&mut self, text: &str) {
        self.chat.set(text);
        self.mark(Part::Chat);
    }

    pub fn move_knob(&mut self, at: (f32, f32)) {
        self.knob = at;
        self.mark(Part::Stick);
    }

    pub fn show_stick(&mut self) {
        if !self.touch {
            self.touch = true;
            self.mark_all();
        }
    }

    pub fn typing(&self) -> bool {
        self.chat.focused || self.town.focused
    }

    pub fn question(&self, i: usize) -> Option<String> {
        self.book.as_ref()?.questions.get(i).cloned()
    }

    /// A question can be sent: someone is there and not still answering.
    pub fn can_send(&self) -> bool {
        self.book.as_ref().is_some_and(|b| b.talking.is_some() && !b.thinking)
    }

    pub fn talking(&self) -> bool {
        self.talking_to.is_some()
    }

    fn chatting(&self) -> bool {
        self.talking() && !self.minimised && !self.wardrobe
    }

    // ---------- where things are ----------

    fn narrow(&self) -> bool {
        self.win.0 <= NARROW
    }

    /// A panel's width: with larger text it is wider, as long as it fits.
    fn wide(&self, w: f32) -> f32 {
        theme::line(w).min(self.win.0 - 24.0)
    }

    fn map_size(&self) -> (f32, f32) {
        if self.large {
            (248.0, 150.0)
        } else if self.narrow() {
            (104.0, 60.0)
        } else {
            (132.0, 70.0)
        }
    }

    fn layout(&mut self) {
        if !std::mem::take(&mut self.stale) || self.win.0 <= 0.0 {
            return;
        }
        let (notebook_w, chat_w) = (self.wide(NOTEBOOK_W), self.wide(CHAT_W));
        let mut none = Vec::new();
        self.notes_h = measure(notebook_w, |cv| self.notes(cv, 0.0, 0.0, notebook_w, &mut none));
        self.lines_h = measure(chat_w, |cv| self.lines(cv, 0.0, 0.0, chat_w - 24.0));
        self.asks_h = measure(chat_w, |cv| self.asks(cv, 0.0, 0.0, chat_w - 24.0, &mut none));
        let wardrobe_w = self.wardrobe_card().2;
        self.rows_h = measure(wardrobe_w, |cv| self.rows(cv, 0.0, 0.0, wardrobe_w, &mut none));
        self.notes_scroll.layout(self.notes_h, self.notes_view().3);
        self.chat_scroll.layout(self.lines_h, self.lines_view());
        self.wardrobe_scroll.layout(self.rows_h, self.wardrobe_card().3 - FOOT);
    }

    fn lines_view(&self) -> f32 {
        self.lines_h.min((self.win.1 * 0.32).max(60.0))
    }

    /// The notebook's card, in the window.
    fn notebook_card(&self) -> R {
        let wide = self.wide(NOTEBOOK_W);
        let max = if self.narrow() { self.win.1 * 0.45 } else { self.win.1 - 24.0 };
        let h = if self.folded { HEAD } else { (HEAD + self.notes_h).min(max) };
        let top = if self.narrow() { 48.0 } else { 12.0 };
        (self.win.0 - wide - 12.0, top, wide, h.round())
    }

    fn notes_view(&self) -> R {
        let c = self.notebook_card();
        (c.0, c.1 + HEAD, c.2, c.3 - HEAD)
    }

    fn wardrobe_card(&self) -> R {
        if self.narrow() {
            let h = (self.win.1 * 0.56).round();
            (12.0, self.win.1 - h, self.win.0 - 24.0, h)
        } else {
            let wide = self.wide(WARDROBE_W);
            (self.win.0 - wide - 12.0, 12.0, wide, self.win.1 - 24.0)
        }
    }

    fn chat_card(&self) -> R {
        let wide = self.wide(CHAT_W);
        let h = if self.minimised { 36.0 } else { 40.0 + self.lines_view() + 8.0 + if self.asks_h > 0.0 { self.asks_h + 8.0 } else { 0.0 } + INPUT + 12.0 };
        (((self.win.0 - wide) / 2.0).round(), (self.win.1 - 12.0 - h).round(), wide, h.round())
    }

    /// The card of a part in the window (what takes the pointer), `None` when
    /// it does not show.
    fn card(&self, p: Part) -> Option<R> {
        let playing = self.book.is_some() && !self.wardrobe;
        match p {
            Part::Window => Some((4.0, 4.0, 72.0, 34.0)),
            Part::Map => {
                let shown = !self.wardrobe && !self.chatting() && self.map.as_ref().is_some_and(|m| !m.inside);
                let size = self.map_size().0;
                let h = size + 8.0 + 34.0;
                let top = if self.narrow() { self.win.1 - 18.0 - 132.0 - h } else { 46.0 };
                shown.then_some((12.0, top, size.max(120.0), h))
            }
            Part::Tools => {
                let left = if self.touch { self.win.0 - 14.0 - 92.0 } else { 14.0 };
                (!self.wardrobe && !(self.chatting() && self.narrow())).then_some((left, self.win.1 - 14.0 - 42.0, 92.0, 42.0))
            }
            Part::Stick => (self.touch && !self.wardrobe && !self.chatting()).then_some((18.0, self.win.1 - 18.0 - STICK, STICK, STICK)),
            Part::Notebook => playing.then(|| self.notebook_card()),
            Part::Chat => (playing && self.talking()).then(|| self.chat_card()),
            Part::Wardrobe => self.wardrobe.then(|| self.wardrobe_card()),
            Part::Note => self.snack().map(|s| s.pill),
        }
    }

    /// The buffer of a part: its card and the room for the shadow, whole
    /// pixels.
    pub fn rect(&mut self, p: Part) -> Option<R> {
        self.layout();
        let r = inflate(self.card(p)?, M);
        (r.2 > 2.0 * M && r.3 > 2.0 * M).then_some((r.0.round(), r.1.round(), r.2.round(), r.3.round()))
    }

    /// The topmost part at a point.
    pub fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        Part::ALL.into_iter().rev().find(|p| self.card(*p).is_some_and(|r| inside(r, x, y)))
    }

    fn hit(&self, x: f32, y: f32) -> Option<Act> {
        let p = self.part_at(x, y)?;
        if p == Part::Window {
            return chrome::hit(self.card(Part::Window).map_or(0.0, |r| r.2), 21.0, x, y).map(|c| match c {
                chrome::Control::Close => Act::Close,
                chrome::Control::Fullscreen => Act::Fullscreen,
            });
        }
        self.hits[p as usize].iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, a)| *a)
    }

    /// The buttons of a part and the middle of each, for tests.
    pub fn buttons(&self, p: Part) -> impl Iterator<Item = (Act, (f32, f32))> + '_ {
        self.hits[p as usize].iter().map(|(r, a)| (*a, (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0)))
    }

    // ---------- input ----------

    pub fn pointer(&mut self, at: Option<(f32, f32)>) {
        let hover = at.and_then(|(x, y)| self.hit(x, y));
        if hover == self.hover {
            return;
        }
        for act in [self.hover, hover].into_iter().flatten() {
            for p in Part::ALL {
                if p == Part::Window && matches!(act, Act::Close | Act::Fullscreen) || self.hits[p as usize].iter().any(|(_, a)| *a == act) {
                    self.dirty[p as usize] = true;
                }
            }
        }
        self.hover = hover;
    }

    /// A press at a point of a part. What stays inside the panels is done here
    /// (`None`); the rest is the caller's.
    pub fn press(&mut self, x: f32, y: f32) -> Option<Act> {
        let act = self.hit(x, y);
        let (chat, town) = (act == Some(Act::ChatField), act == Some(Act::TownField));
        if self.chat.focused != chat {
            self.chat.focused = chat;
            self.mark(Part::Chat);
        }
        if self.town.focused != town {
            self.town.focused = town;
            self.mark(Part::Wardrobe);
        }
        let act = act?;
        let rect = Part::ALL.iter().flat_map(|p| &self.hits[*p as usize]).rev().find(|(r, a)| *a == act && inside(*r, x, y)).map(|(r, _)| *r);
        match act {
            Act::ChatField => {
                if let Some(r) = rect {
                    self.chat.click(&self.text, r, x, 14.0);
                }
                self.mark(Part::Chat);
            }
            Act::TownField => {
                if let Some(r) = rect {
                    self.town.click(&self.text, r, x, 14.0);
                }
                self.mark(Part::Wardrobe);
            }
            Act::MapSize => {
                self.large = !self.large;
                self.mark(Part::Map);
            }
            Act::Fold => {
                self.folded = !self.folded;
                self.stale = true;
                self.mark(Part::Notebook);
            }
            Act::HideChat | Act::ShowChat => {
                self.minimised = act == Act::HideChat;
                self.mark_all();
            }
            Act::Suggest => {
                let name = suggest_town(self.town.text());
                self.town.set(&name);
                self.mark(Part::Wardrobe);
            }
            Act::Pick(choice, value) => {
                let key = self.choices.get(choice)?.key.clone();
                self.look.insert(key, value);
                self.mark(Part::Wardrobe);
                return Some(Act::Look);
            }
            _ => return Some(act),
        }
        None
    }

    pub fn wheel(&mut self, x: f32, y: f32, dy: f32) {
        let Some(p) = self.part_at(x, y) else { return };
        let moved = match p {
            Part::Notebook => self.notes_scroll.by(dy),
            Part::Chat => self.chat_scroll.by(dy),
            Part::Wardrobe => self.wardrobe_scroll.by(dy),
            _ => false,
        };
        if moved {
            self.mark(p);
        }
    }

    /// The scrolled parts that are still moving are painted again.
    pub fn animate(&mut self) {
        if self.note.as_ref().is_some_and(|n| Instant::now() >= n.until) {
            self.note = None;
        }
        for (moving, p) in [(self.notes_scroll.running(), Part::Notebook), (self.chat_scroll.running(), Part::Chat), (self.wardrobe_scroll.running(), Part::Wardrobe)] {
            if moving {
                self.mark(p);
            }
        }
    }

    /// A key while a field has them.
    pub fn key(&mut self, k: Key) -> Option<Act> {
        let (field, part, done) = if self.chat.focused {
            (&mut self.chat, Part::Chat, Act::Send)
        } else if self.town.focused {
            (&mut self.town, Part::Wardrobe, Act::Done)
        } else {
            return None;
        };
        if k.code == lite_ui::keys::code::ESC {
            field.focused = false;
            self.mark(part);
            return None;
        }
        match field.key(k) {
            FieldEvent::Submit => Some(done),
            FieldEvent::Ignored => None,
            _ => {
                self.mark(part);
                None
            }
        }
    }

    pub fn paste(&mut self, s: &str) {
        if self.chat.focused {
            self.chat.insert(s);
            self.mark(Part::Chat);
        } else if self.town.focused {
            self.town.insert(s);
            self.mark(Part::Wardrobe);
        }
    }

    // ---------- painting ----------

    fn over(&self, act: Act) -> f32 {
        if self.hover == Some(act) {
            1.0
        } else {
            0.0
        }
    }

    /// Paints part `p` whole, in window coordinates shifted to its buffer at
    /// `r` ([`Panels::rect`]).
    pub fn paint(&mut self, p: Part, cv: &mut Canvas, r: R) {
        let Some(card) = self.card(p) else { return };
        let mut hits = Vec::new();
        cv.shifted(-r.0, -r.1, |cv| match p {
            Part::Window => {
                fill_rrect(cv, card.0, card.1, card.2, card.3, card.3 / 2.0, panel_color(0.92));
                let hover = match self.hover {
                    Some(Act::Close) => Some(chrome::Control::Close),
                    Some(Act::Fullscreen) => Some(chrome::Control::Fullscreen),
                    _ => None,
                };
                chrome::paint(cv, self.card(Part::Window).map_or(0.0, |r| r.2), 21.0, self.full, hover);
            }
            Part::Map => self.paint_map(cv, card, &mut hits),
            Part::Tools => self.paint_tools(cv, card, &mut hits),
            Part::Stick => {
                let (cx, cy) = (card.0 + STICK / 2.0, card.1 + STICK / 2.0);
                fill_circle(cv, cx, cy, STICK / 2.0, rgba(255, 255, 255, 0.45));
                fill_circle(cv, cx, cy, STICK / 2.0 - 2.0, rgba(255, 255, 255, 0.22));
                fill_circle(cv, cx + self.knob.0, cy + self.knob.1 + 2.0, KNOB / 2.0, rgba(40, 50, 80, 0.2));
                fill_circle(cv, cx + self.knob.0, cy + self.knob.1, KNOB / 2.0, rgba(255, 255, 255, 0.92));
            }
            Part::Notebook => self.paint_notebook(cv, card, &mut hits),
            Part::Chat => self.paint_chat(cv, card, &mut hits),
            Part::Wardrobe => self.paint_wardrobe(cv, card, &mut hits),
            Part::Note => self.paint_note(cv, &mut hits),
        });
        self.hits[p as usize] = hits;
    }

    fn paint_note(&mut self, cv: &mut Canvas, hits: &mut Hits) {
        let Some((snack, act)) = self.snack().zip(self.note.as_ref().map(|n| n.act)) else { return };
        let over = act.map_or(0.0, |(a, _)| self.over(a));
        let accent = theme::current().color("palette.accent");
        snack.paint(cv, &mut self.text, act.map(|(_, l)| l), over, |cv, cx, cy| _ = icon::draw(cv, "ui/download", cx, cy, 16.0, accent));
        if let (Some(r), Some((a, _))) = (snack.action, act) {
            hits.push((r, a));
        }
    }

    fn paint_map(&mut self, cv: &mut Canvas, card: R, hits: &mut Hits) {
        let (size, metres) = self.map_size();
        let x = card.0 + (card.2 - size) / 2.0;
        fill_circle(cv, x + size / 2.0, card.1 + size / 2.0 + 2.0, size / 2.0 + 2.0, rgba(40, 50, 80, 0.16));
        if let Some(map) = self.map.take() {
            map.paint(cv, &mut self.text, x, card.1, size, metres, self.large);
            self.map = Some(map);
        }
        hits.push(((x, card.1, size, size), Act::MapSize));
        let bar = (card.0 + (card.2 - 120.0) / 2.0, card.1 + size + 8.0, 120.0, 34.0);
        fill_rrect(cv, bar.0, bar.1, bar.2, bar.3, 17.0, panel_color(0.92));
        const RIDES: [(&str, &str); 3] = [("walk", "ui/walk"), ("bike", "ui/bike"), ("car", "ui/car")];
        let chosen = RIDES.iter().position(|(k, _)| *k == self.ride).unwrap_or(0);
        let over = RIDES.map(|(k, _)| self.over(Act::Ride(k)));
        let cells = widgets::segmented(cv, &mut self.text, bar, &["", "", ""], chosen, |i| over[i]);
        let t = theme::current();
        for (i, (cell, (ride, glyph))) in cells.into_iter().zip(RIDES).enumerate() {
            let ink = t.color(if i == chosen { "palette.on_accent" } else { "palette.text" });
            icon::draw(cv, glyph, cell.0 + cell.2 / 2.0, cell.1 + cell.3 / 2.0, 18.0, ink);
            hits.push((cell, Act::Ride(ride)));
        }
    }

    fn paint_tools(&mut self, cv: &mut Canvas, card: R, hits: &mut Hits) {
        let sound = if self.sound { "hud/volume-3" } else { "hud/volume-muted" };
        for (i, (act, glyph)) in [(Act::OpenWardrobe, "ui/user"), (Act::Sound, sound)].into_iter().enumerate() {
            let (cx, cy) = (card.0 + 21.0 + i as f32 * 50.0, card.1 + 21.0);
            fill_circle(cv, cx, cy + 2.0, 21.0, rgba(40, 50, 80, 0.14));
            let r = (cx - 21.0, cy - 21.0, 42.0, 42.0);
            IconButton::new(glyph).size(19.0).fill(panel_color(0.92)).paint(cv, r, self.over(act));
            hits.push((r, act));
        }
    }

    fn paint_notebook(&mut self, cv: &mut Canvas, card: R, hits: &mut Hits) {
        let Some(book) = &self.book else { return };
        widgets::card(cv, card, RADIUS, panel_color(1.0));
        let title = format!("{} \u{b7} {} {}", w("notebook"), w("level"), book.level).to_uppercase();
        editorial::eyebrow(cv, &mut self.text, card.0 + PAD, card.1 + HEAD / 2.0 + 4.0, &title, None);
        let ink = theme::current().color("palette.muted");
        let glyph = if self.folded { "ui/chevron-down" } else { "ui/chevron-up" };
        let fold = (card.0 + card.2 - 37.0, card.1 + HEAD / 2.0 - 15.0, 30.0, 30.0);
        IconButton::new(glyph).color(ink).paint(cv, fold, self.over(Act::Fold));
        hits.push(((card.0, card.1, card.2, HEAD), Act::Fold));
        if self.folded {
            return;
        }
        let view = self.notes_view();
        let top = view.1 - self.notes_scroll.offset();
        let mut inner = Vec::new();
        clipped(cv, view, |cv| {
            self.notes(cv, view.0, top, view.2, &mut inner);
        });
        keep_inside(&mut inner, view, hits);
        self.notes_scroll.paint_bar(cv, view);
    }

    /// The notebook's body from `y`, `width` wide; its end.
    fn notes(&mut self, cv: &mut Canvas, x: f32, y: f32, width: f32, hits: &mut Hits) -> f32 {
        let Some(book) = self.book.clone() else { return y };
        let t = theme::current();
        let (ink, muted) = (t.color("palette.text"), t.color("palette.muted"));
        let (x, width) = (x + PAD, width - 2.0 * PAD);
        let mut y = y;
        let go = |cv: &mut Canvas, me: &Panels, cx: f32, cy: f32, target: i32, hits: &mut Hits| {
            IconButton::new("ui/navigator").paint(cv, (cx - 15.0, cy - 15.0, 30.0, 30.0), me.over(Act::Go(target)));
            hits.push(((cx - 16.0, cy - 16.0, 32.0, 32.0), Act::Go(target)));
        };
        match book.phase.as_str() {
            "waiting" => {
                let town = book.room == "town";
                let line = w(if book.room == "office" { "waiting" } else { "toOffice" });
                let max = if town { width - 90.0 } else { width };
                let end = wrapped(cv, &mut self.text, line, x, y + 16.0, 13.0, Weight::Medium, ink, max, 18.0);
                if town {
                    let cy = (y + end - 6.0) / 2.0;
                    self.text.draw_right(cv, &format!("{} m", book.office), x + width - 38.0, cy + 4.0, 12.0, Weight::Regular, muted);
                    go(cv, self, x + width - 15.0, cy, -1, hits);
                }
                y = end + 4.0;
            }
            "solved" | "failed" => {
                let color = t.color(if book.phase == "solved" { "palette.accent" } else { "palette.danger" });
                y = wrapped(cv, &mut self.text, w(&book.phase), x, y + 20.0, 18.0, Weight::Medium, color, width, 23.0);
                let b = Button::new(w("next"), ButtonKind::Primary);
                let r = (x, y - 8.0, b.width(&self.text), 34.0);
                let over = self.over(Act::NextCase);
                b.paint(cv, &mut self.text, r, over);
                hits.push((r, Act::NextCase));
                y += 40.0;
            }
            _ => {}
        }
        if book.talking.is_none() && book.phase == "investigating" && book.room != "town" {
            y = wrapped(cv, &mut self.text, w("nobody"), x, y + 14.0, 12.0, Weight::Regular, muted, width, 16.0) + 2.0;
        }
        if !book.notes.is_empty() {
            editorial::eyebrow(cv, &mut self.text, x, y + 12.0, &w("clues").to_uppercase(), None);
            y += 32.0;
            for note in &book.notes {
                // Beside the middle of the first line's small letters.
                let first = y + (theme::line(18.0) - 18.0) / 2.0;
                fill_circle(cv, x + 4.0, first - 4.5, 2.0, muted);
                y = wrapped(cv, &mut self.text, note, x + 16.0, y, 13.0, Weight::Regular, ink, width - 16.0, 18.0) + 4.0;
            }
            y -= 6.0;
        }
        if !book.suspects.is_empty() {
            editorial::eyebrow(cv, &mut self.text, x, y + 12.0, &w("suspects").to_uppercase(), None);
            y += 22.0;
            for (i, s) in book.suspects.iter().enumerate() {
                let town = book.room == "town";
                let away = format!("{} m", s.distance);
                let mut about = vec![s.role.as_str(), s.place.as_str()];
                if town {
                    about.push(&away);
                }
                if s.talked {
                    about.push(w("talked"));
                }
                about.retain(|p| !p.is_empty());
                let mut right = x + width;
                let cy = y + 5.0 + theme::line(16.0);
                if book.phase == "investigating" {
                    let act = Act::Accuse(i as u32);
                    let b = Button::new(w("accuse"), ButtonKind::Secondary).size(12.5);
                    let bw = b.width(&self.text);
                    let r = (right - bw, cy - 14.0, bw, 28.0);
                    let over = self.over(act);
                    b.paint(cv, &mut self.text, r, over);
                    hits.push((r, act));
                    right -= bw + 4.0;
                    if town {
                        go(cv, self, right - 15.0, cy, i as i32, hits);
                        right -= 34.0;
                    }
                }
                let max = right - x - 6.0;
                let under = wrapped(cv, &mut self.text, &s.name, x, y + 16.0, 13.5, Weight::Medium, ink, max, 16.0);
                let end = wrapped(cv, &mut self.text, &about.join(" \u{b7} "), x, under, 12.0, Weight::Regular, muted, max, 15.0);
                y = (end - 6.0).max(y + 42.0);
            }
        }
        let foot = format!("{}: {} \u{b7} {}: {} \u{20ac}", w("score"), book.progress.solved, w("earned"), book.progress.money);
        wrapped(cv, &mut self.text, &foot, x, y + 18.0, 12.0, Weight::Regular, muted, width, 16.0) - 2.0
    }

    fn paint_chat(&mut self, cv: &mut Canvas, card: R, hits: &mut Hits) {
        let Some(book) = &self.book else { return };
        let Some(who) = book.talking.clone() else { return };
        let thinking = book.thinking;
        let t = theme::current();
        if self.minimised {
            let label = i18n::tf("lite.happywalk.talkTo", &[("name", &who.name)]);
            let b = Button::new(&label, ButtonKind::Primary);
            let bw = b.width(&self.text).min(card.2);
            let r = ((card.0 + (card.2 - bw) / 2.0).round(), card.1, bw, card.3);
            let over = self.over(Act::ShowChat);
            b.paint(cv, &mut self.text, r, over);
            hits.push((r, Act::ShowChat));
            return;
        }
        let ink = t.color("palette.text");
        widgets::card(cv, card, 20.0, panel_color(1.0));
        let (x, width) = (card.0 + 12.0, card.2 - 24.0);
        self.text.draw_fit(cv, &format!("{} \u{b7} {}", who.name, who.role), x + 4.0, card.1 + 26.0, 15.0, Weight::Medium, ink, width - 44.0);
        let (cx, cy) = (card.0 + card.2 - 26.0, card.1 + 21.0);
        IconButton::new("ui/chevron-down").color(t.color("palette.muted")).paint(cv, (cx - 15.0, cy - 15.0, 30.0, 30.0), self.over(Act::HideChat));
        hits.push(((cx - 16.0, cy - 16.0, 32.0, 32.0), Act::HideChat));
        let view = (x, card.1 + 40.0, width, self.lines_view());
        let top = view.1 - self.chat_scroll.offset();
        clipped(cv, view, |cv| {
            self.lines(cv, x, top, width);
        });
        self.chat_scroll.paint_bar(cv, view);
        let mut y = view.1 + view.3 + 8.0;
        if self.asks_h > 0.0 {
            y = self.asks(cv, x, y, width, hits) + 8.0;
        }
        // The input: built once and kept, whatever the rest does.
        let send = (card.0 + card.2 - 12.0 - INPUT, y, INPUT, INPUT);
        let mut left = x;
        if self.mic {
            let r = (x, y, INPUT, INPUT);
            let b = IconButton::new("ui/mic").size(19.0);
            let b = if self.listening { b.accent() } else { b.fill(fade(t.color("palette.accent"), 0.14)) };
            b.paint(cv, r, self.over(Act::Mic));
            hits.push((r, Act::Mic));
            left += INPUT + 6.0;
        }
        let field = (left, y + 1.0, send.0 - 6.0 - left, INPUT - 2.0);
        let hint = w(if self.no_mic { "noMic" } else if self.listening { "listening" } else { "write" });
        self.chat.paint(cv, &mut self.text, field, 14.0, hint);
        if !thinking {
            hits.push((field, Act::ChatField));
        }
        let ready = !thinking && !self.chat.is_empty();
        IconButton::new("ui/send").active(ready).disabled(!ready).paint(cv, send, self.over(Act::Send));
        if ready {
            hits.push((send, Act::Send));
        }
    }

    /// The conversation from `y`; its end.
    fn lines(&mut self, cv: &mut Canvas, x: f32, y: f32, width: f32) -> f32 {
        let step = theme::line(20.0);
        let Some(book) = self.book.clone() else { return y };
        let Some(who) = book.talking else { return y };
        let t = theme::current();
        let (ink, muted) = (t.color("palette.text"), t.color("palette.muted"));
        let mut y = y;
        let mut cuts = Vec::new();
        for l in &book.chat {
            if !matches!(l.from.as_str(), "you" | "them") {
                y = self.note(cv, &l.text, x, y, width, muted);
                continue;
            }
            let you = l.from == "you";
            let max = width * 0.85 - 24.0;
            self.text.wrap(&l.text, 14.0, Weight::Regular, max, &mut cuts);
            let wide = cuts.iter().map(|(a, b)| self.text.width(l.text[*a..*b].trim_end(), 14.0, Weight::Regular)).fold(0.0, f32::max);
            let (bw, bh) = ((wide + 25.0).ceil(), cuts.len() as f32 * step + 14.0);
            let bx = if you { x + width - bw } else { x };
            let (bg, fg) = if you { (t.color("palette.accent"), t.color("palette.on_accent")) } else { (fade(ink, 0.07), ink) };
            fill_rrect(cv, bx, y, bw, bh, 15.0, bg);
            for (i, (a, b)) in cuts.iter().enumerate() {
                self.text.draw(cv, l.text[*a..*b].trim_end(), bx + 12.0, (y + 11.0 + step / 2.0 + i as f32 * step).round(), 14.0, Weight::Regular, fg);
            }
            y += bh + 6.0;
        }
        if book.thinking {
            y = self.note(cv, &i18n::tf("lite.happywalk.thinking", &[("name", &who.name)]), x, y, width, muted);
        } else if book.chat.is_empty() {
            y = self.note(cv, w("start"), x, y, width, muted);
        }
        y
    }

    fn note(&mut self, cv: &mut Canvas, s: &str, x: f32, y: f32, width: f32, color: Color) -> f32 {
        let step = theme::line(18.0);
        let mut cuts = Vec::new();
        self.text.wrap(s, 13.0, Weight::Italic, width - 20.0, &mut cuts);
        for (i, (a, b)) in cuts.iter().enumerate() {
            self.text.draw_center(cv, s[*a..*b].trim_end(), x + width / 2.0, (y + 7.0 + step / 2.0 + i as f32 * step).round(), 13.0, Weight::Italic, color);
        }
        y + cuts.len() as f32 * step + 8.0
    }

    /// The suggested questions, until the first one is asked; their end.
    fn asks(&mut self, cv: &mut Canvas, x: f32, y: f32, width: f32, hits: &mut Hits) -> f32 {
        let Some(book) = self.book.clone() else { return y };
        let asked = book.chat.iter().any(|l| l.from == "you");
        if asked || book.talking.as_ref().is_none_or(|p| p.who == "client") {
            return y;
        }
        let widths: Vec<f32> = book.questions.iter().map(|q| data::chip_width(&self.text, q, false, false)).collect();
        let mut cells = Vec::new();
        let end = data::flow(widths, x, y, width, data::CHIP_H, 6.0, &mut cells);
        for (i, r) in cells.into_iter().enumerate() {
            let label = self.text.fit(&book.questions[i], 13.0, Weight::Medium, r.2 - 24.0);
            let over = self.over(Act::Question(i));
            data::chip(cv, &mut self.text, r, &label, None, false, over, None);
            hits.push((r, Act::Question(i)));
        }
        end
    }

    fn paint_wardrobe(&mut self, cv: &mut Canvas, card: R, hits: &mut Hits) {
        widgets::card(cv, card, 20.0, panel_color(1.0));
        let view = (card.0, card.1, card.2, card.3 - FOOT);
        let top = view.1 - self.wardrobe_scroll.offset();
        let mut inner = Vec::new();
        clipped(cv, view, |cv| {
            self.rows(cv, view.0, top, view.2, &mut inner);
        });
        keep_inside(&mut inner, view, hits);
        self.wardrobe_scroll.paint_bar(cv, view);
        let cy = card.1 + card.3 - FOOT / 2.0;
        editorial::hairline(cv, card.0 + PAD, card.1 + card.3 - FOOT, card.2 - 2.0 * PAD);
        let (ax, bx) = (card.0 + 34.0, card.0 + card.2 - 36.0);
        for (x, act, b) in [(ax, Act::Random, IconButton::new("ui/refresh")), (bx, Act::Done, IconButton::new("ui/check").accent())] {
            let r = (x - 20.0, cy - 20.0, 40.0, 40.0);
            b.paint(cv, r, self.over(act));
            hits.push((r, act));
        }
    }

    /// The wardrobe's rows from `y`; their end. The town comes first: it is the
    /// player's own, and its name is the city.
    fn rows(&mut self, cv: &mut Canvas, x: f32, y: f32, width: f32, hits: &mut Hits) -> f32 {
        let (x, width) = (x + 18.0, width - 36.0);
        let mut y = y + 18.0;
        editorial::eyebrow(cv, &mut self.text, x, y + 9.0, &w("city").to_uppercase(), None);
        y += theme::line(20.0);
        let field = (x, y, width - 46.0, 36.0);
        self.town.paint(cv, &mut self.text, field, 14.0, "");
        hits.push((field, Act::TownField));
        let r = (x + width - 36.0, y, 36.0, 36.0);
        IconButton::new("ui/magic-wand").paint(cv, r, self.over(Act::Suggest));
        hits.push((r, Act::Suggest));
        y += 52.0;
        let mut cells = Vec::new();
        let choices = std::mem::take(&mut self.choices);
        for (i, c) in choices.iter().enumerate() {
            editorial::eyebrow(cv, &mut self.text, x, y + 9.0, &word("choice", &c.key).to_uppercase(), None);
            y += theme::line(20.0);
            let chosen = self.look.get(&c.key).copied().unwrap_or(0);
            if c.kind == "style" {
                let labels: Vec<&str> = c.names.iter().map(|n| word("style", n)).collect();
                let widths = labels.iter().map(|l| data::chip_width(&self.text, l, false, false));
                y = data::flow(widths, x, y, width, data::CHIP_H, 6.0, &mut cells);
                for (v, r) in cells.iter().enumerate() {
                    let act = Act::Pick(i, v as u8);
                    let over = self.over(act);
                    data::chip(cv, &mut self.text, *r, labels[v], None, chosen == v as u8, over, None);
                    hits.push((*r, act));
                }
            } else {
                // An optional color has "none" first (0), its colors from 1.
                let colors: Vec<Option<Color>> = c.optional.then_some(None).into_iter().chain(c.colours.iter().map(|h| theme::parse_hex(h).ok())).collect();
                y = data::flow(colors.iter().map(|_| swatches::DOT), x, y, width, swatches::DOT, 6.0, &mut cells);
                for (v, r) in cells.iter().enumerate() {
                    let act = Act::Pick(i, v as u8);
                    swatches::dot(cv, *r, colors[v], chosen == v as u8, self.over(act));
                    hits.push((*r, act));
                }
            }
            y += 16.0;
        }
        self.choices = choices;
        y
    }
}

/// The hit areas of a scrolled part, cut to what shows.
fn keep_inside(inner: &mut Hits, view: R, hits: &mut Hits) {
    for (r, act) in inner.drain(..) {
        let (top, bottom) = (r.1.max(view.1), (r.1 + r.3).min(view.1 + view.3));
        if bottom > top {
            hits.push(((r.0, top, r.2, bottom - top), act));
        }
    }
}

/// The word for one of the game's own names (`hair_colour`, `ponytail`); one
/// that has none yet is shown as it is.
fn word<'a>(kind: &str, name: &'a str) -> &'a str {
    let s = i18n::tn(if kind == "style" { "lite.happywalk.style" } else { "lite.happywalk.choice" }, name);
    if s.is_empty() {
        name
    } else {
        s
    }
}

/// A town name to suggest, sweet and a little silly, different from `not`.
pub fn suggest_town(not: &str) -> String {
    let names: Vec<&str> = w("towns").split('|').map(str::trim).filter(|n| !n.is_empty() && *n != not).collect();
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() as usize / 1000).unwrap_or(0);
    names.get(n % names.len().max(1)).unwrap_or(&"Pastel Bay").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_ui::hosted::Hosted;

    fn panels() -> Panels {
        i18n::load_str(include_str!("../i18n/en.json"), None);
        let look = BTreeMap::from([("skin".to_string(), 1), ("hair".to_string(), 2)]);
        let mut p = Panels::new(&happywalk_game::bridge::exports::hw_look_options(), look, "Pandolce", true, true);
        p.resize(1000.0, 700.0);
        p
    }

    fn paint(p: &mut Panels, part: Part) {
        let r = p.rect(part).unwrap();
        let mut h = Hosted::new();
        h.resize(r.2 as u32, r.3 as u32, 1.0);
        h.paint((0.0, 0.0, r.2, r.3), |cv| p.paint(part, cv, r));
        assert!(h.data().iter().any(|b| *b != 0), "{part:?} is empty");
    }

    fn press(p: &mut Panels, act: Act) -> Option<Act> {
        let r = Part::ALL.iter().flat_map(|q| &p.hits[*q as usize]).find(|(_, a)| *a == act).unwrap_or_else(|| panic!("{act:?} is nowhere")).0;
        p.press(r.0 + r.2 / 2.0, r.1 + r.3 / 2.0)
    }

    const BOOK: &str = r#"{"phase":"investigating","case":1,"level":1,"notes":["All the bread is gone"],
        "suspects":[{"name":"Ada","role":"baker","place":"the bakery","talked":false,"distance":45},{"name":"Bo","role":"florist","place":"at home","talked":true,"distance":80}],
        "progress":{"case":0,"solved":1,"failed":0,"money":60},"talking":{"who":"0","name":"Ada","role":"baker"},"chat":[],"thinking":false,
        "questions":["Where were you?","Did you see anything strange?"],"room":"town","office":20}"#;

    #[test]
    fn the_notebook_sends_the_character_and_accuses() {
        let mut p = panels();
        p.set_book(BOOK);
        paint(&mut p, Part::Notebook);
        assert_eq!(press(&mut p, Act::Go(1)), Some(Act::Go(1)));
        assert_eq!(press(&mut p, Act::Accuse(0)), Some(Act::Accuse(0)));
        assert_eq!(press(&mut p, Act::Fold), None);
        assert!(p.notebook_card().3 == HEAD);
    }

    #[test]
    fn the_chat_types_and_sends_and_keeps_its_text() {
        let mut p = panels();
        p.set_book(BOOK);
        paint(&mut p, Part::Chat);
        assert_eq!(press(&mut p, Act::Question(1)), Some(Act::Question(1)));
        assert_eq!(press(&mut p, Act::ChatField), None);
        assert!(p.typing());
        let key = |ch| Key { code: 0, ch: Some(ch), letter: None, ctrl: false, shift: false, alt: false };
        p.key(key('h'));
        p.key(key('i'));
        p.set_book(BOOK);
        assert_eq!(p.chat.text(), "hi");
        assert_eq!(p.key(Key { code: lite_ui::keys::code::ENTER, ..key('\r') }), Some(Act::Send));
        paint(&mut p, Part::Chat);
        assert_eq!(press(&mut p, Act::HideChat), None);
        paint(&mut p, Part::Chat);
        assert_eq!(press(&mut p, Act::ShowChat), None);
        // Walking away ends it.
        p.set_book(&BOOK.replace(r#""talking":{"who":"0","name":"Ada","role":"baker"}"#, r#""talking":null"#));
        assert!(p.rect(Part::Chat).is_none() && !p.typing());
    }

    #[test]
    fn the_wardrobe_picks_a_look_and_a_town() {
        let mut p = panels();
        assert!(p.rect(Part::Wardrobe).is_none());
        p.set_wardrobe(true);
        paint(&mut p, Part::Wardrobe);
        assert_eq!(press(&mut p, Act::Pick(0, 3)), Some(Act::Look));
        assert_eq!(p.look["skin"], 3);
        press(&mut p, Act::Suggest);
        assert_ne!(p.town.text(), "Pandolce");
        assert_eq!(press(&mut p, Act::Done), Some(Act::Done));
        // Everything can be reached by scrolling.
        assert!(p.rows_h > p.wardrobe_card().3 - FOOT);
        let c = p.wardrobe_card();
        p.wheel(c.0 + 5.0, c.1 + 50.0, 40.0);
        assert!(p.take_dirty(Part::Wardrobe));
    }

    #[test]
    fn a_note_offers_its_button_and_goes() {
        let mut p = panels();
        assert!(p.rect(Part::Note).is_none());
        p.say("clipNeeds", Some((Act::GetCapture, "clipGet")));
        paint(&mut p, Part::Note);
        assert_eq!(press(&mut p, Act::GetCapture), Some(Act::GetCapture));
        p.hush();
        assert!(p.rect(Part::Note).is_none());
    }

    /// The text sizes a user can choose: nothing runs out of its panel, and what
    /// is longer than its panel scrolls.
    #[test]
    fn larger_text_wraps_and_scrolls() {
        for win in [(1000.0, 700.0), (380.0, 700.0)] {
            let mut p = panels();
            p.resize(win.0, win.1);
            p.set_book(BOOK);
            p.rect(Part::Notebook);
            let small = (p.notes_h, p.lines_h);
            for k in [1.4, 1.6] {
                theme::set_text_scale(k);
                p.folded = false;
                p.mark_all();
                for part in [Part::Notebook, Part::Chat] {
                    paint(&mut p, part);
                    let c = p.card(part).unwrap();
                    assert!(c.0 >= 0.0 && c.1 >= 0.0 && c.0 + c.2 <= win.0 && c.1 + c.3 <= win.1, "{part:?} at {k}: {c:?}");
                    for (r, act) in &p.hits[part as usize] {
                        assert!(r.0 >= c.0 - 1.0 && r.0 + r.2 <= c.0 + c.2 + 1.0, "{act:?} at {k}: {r:?} in {c:?}");
                    }
                }
                // Lines grow with their text.
                assert!(p.lines_h > small.1);
                assert!(p.notes_h > small.0 || p.notebook_card().2 > NOTEBOOK_W);
            }
            theme::set_text_scale(1.0);
        }
    }

    #[test]
    fn every_name_of_the_wardrobe_has_a_word() {
        let p = panels();
        for c in &p.choices {
            assert!(i18n::has(&format!("lite.happywalk.choice.{}", c.key)), "{}", c.key);
            for n in &c.names {
                assert!(i18n::has(&format!("lite.happywalk.style.{n}")), "{n}");
            }
        }
    }

    #[test]
    fn a_map_is_painted_and_grows() {
        let mut p = panels();
        let lots = "HSPQVKW".repeat(33);
        p.set_map(&format!(
            r#"{{"x":3.0,"z":-4.0,"facing":0.6,"chunk":[0,0],"reach":7,"pitch":27.2,"paved":22.0,"lots":"{}","targets":[{{"kind":"scene","x":400,"z":0,"label":"","goal":true}},{{"kind":"home","x":10,"z":5,"label":"","goal":false}}],"route":[[5,5]],"events":[{{"kind":"concert","x":8,"z":8}}],"inside":false}}"#,
            &lots[..225]
        ));
        paint(&mut p, Part::Map);
        let small = p.rect(Part::Map).unwrap().2;
        press(&mut p, Act::MapSize);
        assert!(p.rect(Part::Map).unwrap().2 > small);
        assert_eq!(press(&mut p, Act::Ride("bike")), Some(Act::Ride("bike")));
    }
}
