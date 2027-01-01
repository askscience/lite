//! The other face of the window, for the experimental session (`LITE_LOOM=1`): the slide has
//! the window; the deck, what goes on a slide, the notes and the time of the talk come beside
//! what is touched ([`lite_ui::loom`]), and what was done to the deck are the points of its
//! thread. A slide with nothing on it waits in fog. What was there stays: the stage,
//! the strip of the slides, the notes and the tools have places on the widgets, and
//! [`crate::input`] goes on driving them.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Instant;

use lite_compat::odp_spec as spec;
use lite_impress_core::model::DeckSlide;
use lite_office::shell::{Ev, Part};
use lite_ui::app::{App as _, Cx, Pointer};
use lite_ui::canvas::{clipped, fill_rrect, zoomed, Canvas};
use lite_ui::i18n::{tf, tn};
use lite_ui::keys::code;
use lite_ui::loom::{Fog, Grow, Knot, Look, Loom, Mark, Out, Pen, Place, Tile, AMBER, BLUE, CORAL, GREEN, PINK, RADIUS};
use lite_ui::menu::{Entry, Item};
use lite_ui::text::baseline;
use lite_ui::textarea::TaStyle;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{feedback, formatbar, inside, Key, Text, Weight, R};

use crate::rehearse::{self, Clock};
use crate::stage::Show;
use crate::{input, present, t, tag, view, Act, Impress};

/// The session that has this face says so.
const ASKED: &str = "LITE_LOOM";

/// What can be touched on the widgets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tap {
    Do(Act),
    /// Item of a menu of the application, by its tag.
    Menu(u32, u32),
    /// The widget grows.
    More(&'static str),
    Turn(usize),
    /// The clock goes on, or stops.
    Clock,
    Zero,
    /// Full screen, from the first slide or from this one.
    Present(bool),
    /// The slide that is empty: the assistant fills it, or it goes.
    Fill,
    Remove,
}

const SIDE: Place = [3.0, 0.0, 2.0, 4.0];
const STAGE: Place = [0.0, 0.0, 3.0, 3.0];
const LOW: [Place; 2] = [[0.0, 3.0, 1.5, 1.0], [1.5, 3.0, 1.5, 1.0]];

const SLIDE: Tile = Tile::main("slide", [0.0, 0.0, 4.0, 3.0], PINK).grows(Grow::Beside(&[]));
const DECK: Tile = Tile::tool("deck", [0.0, 3.0, 2.0, 0.9], PINK);
const MAKE: Tile = Tile::tool("make", [4.0, 0.0, 1.2, 1.2], AMBER).grows(Grow::Beside(&[]));
const NOTES: Tile = Tile::tool("notes", [4.0, 0.0, 1.2, 1.2], GREEN);
const TIME: Tile = Tile::tool("time", [4.0, 3.0, 1.0, 1.0], CORAL).filled().calm();

const TILES: [Tile; 5] = [
    SLIDE,
    MAKE,
    NOTES.grows(Grow::Places(&[("notes", SIDE), ("slide", STAGE), ("deck", LOW[0]), ("time", LOW[1])])),
    TIME.grows(Grow::Places(&[("time", SIDE), ("slide", STAGE), ("deck", LOW[0]), ("notes", LOW[1])])),
    DECK.grows(Grow::Places(&[("deck", [2.0, 0.0, 3.0, 4.0]), ("slide", [0.0, 0.0, 2.0, 3.0]), ("notes", [0.0, 3.0, 1.0, 1.0]), ("time", [1.0, 3.0, 1.0, 1.0])])),
];

/// On a phone the slide has no room beside another that has grown.
const PHONE: [Tile; 5] = [
    SLIDE,
    MAKE,
    NOTES.grows(Grow::Beside(&["time", "deck"])),
    TIME.grows(Grow::Beside(&["notes", "deck"])),
    DECK.grows(Grow::Beside(&["notes", "time"])),
];

/// Before a deck is open: the recent ones.
const HOME: [Tile; 3] = [
    Tile::main("recent", [0.0, 0.0, 4.0, 4.0], PINK),
    Tile::tool("new", [4.0, 0.0, 1.0, 1.0], PINK).filled().stays(),
    Tile::tool("open", [4.0, 1.0, 1.0, 1.0], BLUE).stays(),
];

/// Units of a widget: the row of small words under the grown slide, the button beside the
/// strip of the slides.
const CHIPS: f32 = 50.0;
const BESIDE: f32 = 60.0;
/// Room beside the notes, for their bar.
const SIDES: f32 = 8.0;
/// The part of the grown deck its slides have.
const SLIDES: f32 = 0.26;

pub struct Face {
    pub loom: Loom<Tap>,
    pub clock: Clock,
    text: Text,
    last: Instant,
    /// The second the clock showed last.
    second: u64,
    /// The pointer was on a part with hands of its own.
    on_live: bool,
    /// What the points were made for.
    points: (u64, usize, usize, String),
    s: Shows,
}

/// What the widgets show.
#[derive(Default)]
struct Shows {
    /// The row of the tools, the page of the recent documents.
    tools: R,
    recent: R,
    /// How much of that page is left out over it: its title is the board's.
    skipped: f32,
    /// The colors at the edges of the slide, which the widget goes on with.
    edges: Option<(u64, [Color; 2])>,
    /// The slides that stay empty, by what they are; what the assistant is asked once the
    /// deck is saved; its name.
    left: Vec<usize>,
    ask: Option<(usize, Instant)>,
    who: String,
}

/// The fog over an empty slide.
const EMPTY: u32 = 1;

impl Face {
    pub fn wanted() -> Option<Face> {
        std::env::var_os(ASKED).filter(|v| v == "1")?;
        let look = Look::load();
        look.dress(PINK);
        Some(Face { loom: Loom::new(look).with_all(), clock: Clock::default(), text: Text::new(), last: Instant::now(), second: 0, on_live: false, points: (u64::MAX, 0, 0, String::new()), s: Shows { who: lite_ui::loom::assistant(), ..Shows::default() } })
    }

    /// The scale of the board.
    fn k(&self) -> f32 {
        self.loom.unit()
    }

    /// The names of the decks, over the risen thread.
    fn strip(&self) -> R {
        self.loom.names_area()
    }
}

/// Another deck is there.
pub fn fresh(me: &mut Impress) {
    if let Some(f) = &mut me.face {
        f.clock = Clock::default();
        f.s.edges = None;
        f.s.left.clear();
        f.loom.untouched();
        f.points.0 = u64::MAX;
    }
}

/// A board has the ground of its look, not the app's tint.
pub fn plain(me: &Impress, cx: &mut Cx<Impress>) {
    if me.face.is_some() {
        cx.set_tint(me.sh.id, None);
    }
}

/// Where a menu opens: at the tool pressed, else where the pointer is.
pub fn anchor(me: &Impress) -> Option<R> {
    let f = me.face.as_ref()?;
    let (x, y) = me.sh.pointer;
    let y = if inside(f.s.tools, x, y) { f.s.tools.1 + f.s.tools.3 - 6.0 } else { y };
    Some((x, y, 1.0, 1.0))
}

pub fn grow(me: &mut Impress, cx: &mut Cx<Impress>, id: &str) {
    if let Some(f) = &mut me.face {
        f.loom.grow(Some(id));
    }
    me.relayout(cx);
}

/// Slide `i` shows, here or full screen: the time of the talk is its.
pub fn on_slide(me: &mut Impress, i: usize) {
    if let Some(f) = &mut me.face {
        f.clock.show(i);
    }
}

// ---------- Layout ----------

/// Gives the stage, the strip, the notes and the tools their places on the widgets.
pub fn lay_out(me: &mut Impress) {
    let Some(f) = &mut me.face else { return };
    let (w, h) = (me.sh.w, me.sh.h);
    let phone = w < h * 0.9;
    f.loom.set(if me.sh.home { &HOME } else if phone { &PHONE } else { &TILES });
    f.loom.resize(w, h);
    let none = R::default();
    (me.lay_stage, me.lay_strip, me.lay_notes, f.s.tools) = (none, none, none, none);
    me.sh.lay.title = f.strip();
    if me.sh.home {
        f.s.recent = f.loom.area("recent").unwrap_or_default();
        me.sh.start.layout(&me.sh.text, &me.sh.kind, f.s.recent.2, f.s.recent.3);
        let s = &me.sh.start;
        f.s.skipped = if s.docs.is_empty() { 0.0 } else { s.file(0).1 + s.scroll.offset() - 16.0 };
        me.sh.start.layout(&me.sh.text, &me.sh.kind, f.s.recent.2, f.s.recent.3 + f.s.skipped);
        f.loom.knots(vec![Knot { name: t(me.sh.kind.title).to_string(), hue: PINK }], 0);
        f.points.0 = u64::MAX;
        return;
    }
    let (k, grown) = (f.k(), f.loom.grown());
    // The slide: all of its widget, or under its tools once that has grown.
    let mut pad = 0.0;
    if let (Some("slide"), Some(b)) = (grown, f.loom.body("slide", 14.0)) {
        f.s.tools = (b.0 - 8.0, b.1, b.2 + 16.0, formatbar::HEIGHT);
        let top = b.1 + formatbar::HEIGHT + 4.0;
        me.lay_stage = (b.0, top, b.2, (b.1 + b.3 - CHIPS * k - top).max(36.0));
    } else if let Some(a) = f.loom.area("slide") {
        // On whole pixels, inside the widget.
        let (x, y) = (a.0.ceil(), a.1.ceil());
        let a = (x, y, (a.0 + a.2).floor() - x, (a.1 + a.3).floor() - y);
        me.lay_stage = a;
        let q = me.d.st.room(a.2, a.3);
        // Its corners would reach over the round ones of the widget.
        pad = if ((a.2 - q.2) / 2.0).max((a.3 - q.3) / 2.0) < RADIUS * k { 12.0 * k } else { 0.0 };
    }
    let s = me.lay_stage;
    let q = me.d.st.room((s.2 - 2.0 * pad).max(64.0), (s.3 - 2.0 * pad).max(36.0));
    me.page = ((s.0 + (s.2 - q.2) / 2.0).floor(), (s.1 + (s.3 - q.3) / 2.0).floor(), q.2, q.3);
    if let Some(b) = f.loom.body("deck", 14.0) {
        let page = me.d.st.page();
        let down = grown == Some("deck");
        let was = me.strip.thumb;
        if down {
            let b = f.loom.body("deck", 44.0).unwrap_or(b);
            me.lay_strip = (b.0 - 8.0, b.1, b.2 * SLIDES, b.3);
            me.strip.thumb = (me.lay_strip.2 - 24.0).max(40.0);
        } else {
            let b = (b.0 - 6.0, b.1, (b.2 - BESIDE * k).max(48.0), b.3);
            // No higher than one slide is wide there.
            let tall = (b.3 - 10.0).min((b.2 - 20.0) * page.1 as f32 / page.0 as f32).max(24.0).floor();
            me.strip.thumb = tall;
            me.lay_strip = (b.0, (b.1 + (b.3 - tall - 10.0) / 2.0).floor(), b.2, tall + 10.0);
        }
        me.strip.set_view(me.lay_strip, !down);
        me.strip.set_pages(vec![(160.0, (160.0 * page.1 / page.0) as f32); me.d.st.slides.len()], Vec::new());
        me.strip.active = me.at;
        if was != me.strip.thumb {
            me.strip.reveal(me.at);
        }
    }
    if let Some(b) = f.loom.body("notes", 46.0) {
        let size = (if grown == Some("notes") { 19.0 } else { 15.5 }) * k;
        let style = TaStyle { size: size.max(12.0), line_h: (size.max(12.0) * 1.45).round(), pad: (SIDES, 0.0), framed: false, ..TaStyle::default() };
        if me.notes.style.size != style.size || me.notes.style.framed {
            me.notes.style = style;
            me.notes.relayout(&me.sh.text);
        }
        // Whole rows, with room for the bar beside them.
        let row = style.row_h();
        let rows = (b.3 / row).floor().max(1.0);
        me.lay_notes = (b.0 - SIDES, b.1, b.2 + 2.0 * SIDES, rows * row);
        me.notes.set_rect(me.lay_notes, &me.sh.text);
    }
    // The document's part of the window: what is outside is the shell's.
    let own = [me.lay_stage, me.lay_strip, me.lay_notes];
    let own = || own.iter().filter(|r| r.2 > 0.0 && r.3 > 0.0);
    let (x, y) = own().fold((f32::MAX, f32::MAX), |a, r| (a.0.min(r.0), a.1.min(r.1)));
    let (right, low) = own().fold((0.0f32, 0.0f32), |a, r| (a.0.max(r.0 + r.2), a.1.max(r.1 + r.3)));
    me.sh.lay.body = (x, y, (right - x).max(0.0), (low - y).max(0.0));
    let look = view::look(me);
    let tools = view::tools(me, &look);
    let r = me.face.as_ref().map_or(none, |f| f.s.tools);
    me.sh.tools.layout(if r.3 > 0.0 { &tools } else { &[] }, r);
}

/// The widgets follow the deck and the slide.
pub fn sync(me: &mut Impress, cx: &mut Cx<Impress>) {
    learn(me);
    let at = me.at;
    let Some(f) = &mut me.face else { return };
    f.clock.show(at);
    for id in ["deck", "notes", "time"] {
        if let Some(r) = f.loom.area(id) {
            cx.mark_area(me.sh.id, r);
        }
    }
    cx.mark_area(me.sh.id, f.s.tools);
    cx.mark_area(me.sh.id, f.loom.say_area());
    cx.mark_area(me.sh.id, f.loom.thread_area());
    cx.mark_area(me.sh.id, f.strip());
}

/// The points of the thread.
fn learn(me: &mut Impress) {
    if me.sh.home {
        return;
    }
    let title = me.title();
    let others = other(me).into_iter().map(|r| r.1).collect();
    let Some(f) = &mut me.face else { return };
    let (points, cur) = me.d.points();
    let was = (me.d.rev(), points.len(), cur, title.clone());
    if f.points != was {
        f.loom.others(others);
        let first = Knot { name: title, hue: BLUE };
        f.loom.knots(std::iter::once(first).chain(points.into_iter().map(|(name, hue)| Knot { name, hue })).collect(), cur);
        f.points = was;
    }
}

/// The other decks one can go to from this one.
fn other(me: &Impress) -> Vec<(std::path::PathBuf, String)> {
    crate::STORE.recent().into_iter().map(|r| (r.path, r.title)).filter(|r| me.d.path.as_ref() != Some(&r.0)).take(4).collect()
}

/// Nothing was put on this slide.
fn blank(s: &DeckSlide) -> bool {
    let b = &s.base;
    let texts = [&b.title, &b.subtitle, &b.body, &b.attribution].into_iter().chain(&b.bullets).chain(b.columns.iter().flatten());
    texts.into_iter().all(|t| t.trim().is_empty()) && s.elements.iter().all(|e| e.kind == "text" && e.text.trim().is_empty())
}

/// The slide shown is empty and others are not: it waits.
fn waits(me: &Impress, f: &Shows) -> bool {
    let v = &me.d.st.slides;
    !me.sh.home && me.edit.is_none() && me.object.is_none() && !f.left.contains(&me.at) && v.get(me.at).is_some_and(blank) && v.iter().filter(|s| !blank(s)).count() > 1
}

/// After the pointer or a key did something on the slide: the tools stand beside what was
/// pressed, and go when one writes.
pub fn beside(me: &mut Impress, cx: &mut Cx<Impress>, ev: Option<&Pointer>) {
    if me.face.is_none() || me.sh.home || over(me) || me.show.is_some() {
        return;
    }
    let press = match ev {
        None => false,
        Some(Pointer::Release { button, .. }) if *button == lite_ui::app::BTN_LEFT => true,
        _ => return,
    };
    let at = me.sh.pointer;
    let Some(f) = &me.face else { return };
    if f.loom.grown().is_some() || press && !inside(me.lay_stage, at.0, at.1) {
        return;
    }
    let chosen = me.object.or(match &me.edit {
        Some((crate::Place::Text(i) | crate::Place::Cell(i, ..), _)) => Some(*i),
        _ => None,
    });
    let field = me.edit.as_ref().and_then(|(p, _)| view::typing(me, p)).map(|t| t.0);
    let r = chosen.and_then(|i| me.slide().elements.get(i)).map(crate::stage::rect).or(field).map(|r| view::to_screen(me, r));
    let r = r.unwrap_or((at.0 - 4.0, at.1 - 4.0, 8.0, 8.0));
    let tools: &[&str] = if chosen.is_some() || me.edit.is_some() { &["make", "notes"] } else { &["make", "deck", "time"] };
    let Some(f) = &mut me.face else { return };
    if press && me.drag.is_none() { f.loom.touched(r, tools) } else { f.loom.untouched() }
    me.relayout(cx);
    marks(me, cx);
}

// ---------- Pointer and keys ----------

fn over(me: &Impress) -> bool {
    me.sh.popup.is_some() || me.sh.menu_open()
}

/// Over the slide, the strip, the notes or the tools: the pointer is theirs.
fn live(me: &Impress, f: &Face, ev: &Pointer, x: f32, y: f32) -> bool {
    if me.sh.home || f.loom.growing() || (f.loom.covers(x, y) && ![me.lay_strip, me.lay_notes].iter().any(|r| inside(*r, x, y) && !f.loom.over_thread(y))) {
        return false;
    }
    // What is on a widget goes before the slide under it.
    let button = !matches!(ev, Pointer::Scroll { .. }) && f.loom.under(x, y).is_some();
    [me.lay_strip, me.lay_notes, f.s.tools].iter().any(|r| inside(*r, x, y)) || (!button && inside(me.lay_stage, x, y))
}

/// The pointer on the board; false: it is for the deck, or for what stands over it.
pub fn pointer(me: &mut Impress, cx: &mut Cx<Impress>, ev: &Pointer) -> bool {
    if me.face.is_none() || over(me) || me.drag.is_some() || me.notes.dragging() {
        return false;
    }
    let at = match *ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } | Pointer::Release { x, y, .. } => (x, y),
        Pointer::Scroll { .. } => me.sh.pointer,
        Pointer::Leave => (-1.0, -1.0),
    };
    if let Some(f) = &mut me.face {
        if !matches!(ev, Pointer::Press { .. }) {
            f.loom.see(ev);
        }
    }
    marks(me, cx);
    let Some(f) = &me.face else { return false };
    if !f.loom.holding() {
        let on = live(me, f, ev, at.0, at.1) || me.sh.tools.panel().is_some();
        let left = f.on_live && !on;
        if let Some(f) = &mut me.face {
            f.on_live = on;
        }
        if on {
            return false;
        }
        if left {
            // Nothing there is under the pointer any more.
            let (acts, look) = (view::actions(me), view::look(me));
            let tools = view::tools(me, &look);
            let _ = me.sh.pointer(cx, Pointer::Leave, &acts, &tools);
            input::pointer(me, cx, Pointer::Leave);
        }
    }
    if at.0 >= 0.0 {
        me.sh.pointer = at;
    }
    if let Pointer::Press { .. } = ev {
        input::commit(me, cx);
        if me.notes_focus {
            (me.notes_focus, me.notes.focused) = (false, false);
            cx.mark_area(me.sh.id, me.lay_notes);
        }
    }
    if me.sh.home && !me.face.as_ref().is_some_and(|f| f.loom.covers(at.0, at.1) || f.loom.holding()) && page(me, cx, ev, at) {
        return true;
    }
    let Some(f) = &mut me.face else { return false };
    let was = f.loom.grown();
    let out = f.loom.pointer(ev);
    if was != f.loom.grown() {
        me.relayout(cx);
    }
    if let Some(o) = out {
        told_of(me, cx, o);
    }
    marks(me, cx);
    true
}

/// The page of the recent documents.
fn page(me: &mut Impress, cx: &mut Cx<Impress>, ev: &Pointer, at: (f32, f32)) -> bool {
    use lite_office::start::Hit;
    let (r, skipped) = me.face.as_ref().map_or(Default::default(), |f| (f.s.recent, f.s.skipped));
    if !inside(r, at.0, at.1) {
        return false;
    }
    match ev {
        Pointer::Scroll { dy } => {
            if me.sh.start.scroll.by(*dy) {
                cx.mark_area(me.sh.id, r);
            }
        }
        Pointer::Press { button, .. } if *button == lite_ui::app::BTN_LEFT => match me.sh.start.hit(at.0 - r.0, at.1 - r.1 + skipped) {
            Some(Hit::Open) => input::act(me, cx, Act::Open),
            Some(Hit::File(i)) => {
                if let Some(p) = me.sh.start.docs.get(i as usize).map(|d| d.path.clone()) {
                    input::event(me, cx, Ev::Open(p));
                }
            }
            None => {}
        },
        _ => {}
    }
    true
}

fn marks(me: &mut Impress, cx: &mut Cx<Impress>) {
    let Some(f) = &mut me.face else { return };
    for r in f.loom.dirty() {
        cx.mark_area(me.sh.id, r);
    }
}

/// Letters are words for the assistant as long as nothing is typed in, Alt and the arrows go
/// along the thread, Escape puts a widget back.
pub fn key(me: &mut Impress, cx: &mut Cx<Impress>, k: &Key) -> bool {
    let Some(f) = &me.face else { return false };
    if over(me) || me.sh.tools.panel().is_some() {
        return false;
    }
    let mut k = *k;
    if !f.loom.takes(&k) {
        let calm = me.edit.is_none() && !me.notes_focus && me.drag.is_none();
        let letter = !k.ctrl && k.text().is_some_and(char::is_alphabetic);
        let ours = if k.alt && calm && !me.sh.home {
            letter || matches!(k.code, code::LEFT | code::RIGHT)
        } else {
            calm && (letter || (k.code == code::ESC && (f.loom.grown().is_some() || f.loom.has_tools()) && me.object.is_none()))
        };
        if !ours {
            return false;
        }
        k.alt = false;
    }
    let grown = f.loom.grown();
    let Some(Ok(out)) = me.face.as_mut().map(|f| f.loom.key(&k)) else { return false };
    if grown != me.face.as_ref().and_then(|f| f.loom.grown()) {
        me.relayout(cx);
    }
    if let Some(o) = out {
        told_of(me, cx, o);
    }
    marks(me, cx);
    true
}

fn told_of(me: &mut Impress, cx: &mut Cx<Impress>, out: Out<Tap>) {
    match out {
        Out::Press(h, _) => tap(me, cx, h),
        Out::Drag(..) => {}
        Out::Go(i) => go(me, cx, i),
        Out::Say(s) => ask(&s),
        Out::All => {
            let v = me.window_menu(me.sh.id);
            if let Some(f) = &mut me.face {
                f.loom.everything(&v);
            }
        }
        Out::Run(n) => me.window_menu_run(cx, me.sh.id, n),
        Out::Other(0) => documents(me, cx),
        Out::Other(i) => {
            if let Some(r) = other(me).into_iter().nth(i - 1) {
                input::event(me, cx, Ev::Open(r.0));
            }
        }
    }
}

/// Words for the assistant.
fn ask(s: &str) {
    let msg = format!("ask {s}");
    if s.is_empty() || lite_ui::app::send("lite-chat", &msg) {
        return;
    }
    if let Ok(mut child) = std::process::Command::new("lite-chat").arg(&msg).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// The deck as it was at point `i`.
fn go(me: &mut Impress, cx: &mut Cx<Impress>, i: usize) {
    if me.sh.home {
        return;
    }
    input::commit(me, cx);
    loop {
        let (all, cur) = (me.d.points().0.len(), me.d.points().1);
        if cur == i.min(all) {
            break;
        }
        input::step(me, cx, cur > i);
        if me.d.points().1 == cur {
            break;
        }
    }
}

fn tap(me: &mut Impress, cx: &mut Cx<Impress>, h: Tap) {
    match h {
        Tap::Do(a) => input::act(me, cx, a),
        Tap::Menu(what, id) => input::menu(me, cx, what, id),
        Tap::More(id) => grow(me, cx, id),
        Tap::Turn(i) => me.turn(cx, i),
        Tap::Present(first) => present::start(me, cx, if first { 0 } else { me.at }),
        Tap::Fill => {
            let at = me.at;
            if let Some(f) = &mut me.face {
                f.s.left.push(at);
                f.s.ask = Some((at, Instant::now()));
            }
            // The assistant reads the file: what is not saved is saved first.
            if me.d.dirty() || me.d.path.is_none() {
                input::act(me, cx, Act::Save);
            }
            cx.mark(me.sh.id);
        }
        Tap::Remove => input::act(me, cx, Act::DropSlide),
        Tap::Clock | Tap::Zero => {
            let at = me.at;
            let Some(f) = &mut me.face else { return };
            if h == Tap::Clock { f.clock.turn(at) } else { f.clock.clear() }
            if let Some(r) = f.loom.area("time") {
                cx.mark_area(me.sh.id, r);
            }
        }
    }
}

/// The menu of the deck, under its name: all that is not on a widget.
pub fn documents(me: &mut Impress, cx: &mut Cx<Impress>) {
    let file = me.d.path.is_some();
    let item = |id: u32, label: String, icon: &'static str| Item::new(id, label, icon);
    let own = |k: &str| t(k).to_string();
    let mut rows = vec![Entry::Item(item(1, own("plugin.impress.toolbar.newDeck"), "ui/plus")), Entry::Item(item(2, own("lite.office.open"), "ui/folder-open"))];
    let recent: Vec<Entry> = crate::STORE.recent().iter().take(12).enumerate().map(|(i, r)| Entry::Item(item(100 + i as u32, r.title.clone(), "ui/present"))).collect();
    if !recent.is_empty() {
        rows.push(Entry::Submenu(item(0, own("plugin.impress.widget.recent.name"), "ui/clock"), recent));
    }
    rows.extend([
        Entry::Item(item(7, own("lite.office.home"), "ui/home")),
        Entry::Separator,
        Entry::Item(item(3, own("lite.office.save"), "ui/save").disabled(!me.d.dirty())),
        Entry::Item(item(4, own("lite.office.saveAs"), "ui/save")),
        Entry::Item(item(20, own("plugin.impress.menu.exportPdf"), "ui/file")),
        Entry::Item(item(21, own("plugin.impress.menu.exportPptx"), "ui/present")),
        Entry::Item(item(22, "OpenDocument (.odp)".into(), "ui/present")),
    ]);
    if lite_core::print::available() {
        rows.push(Entry::Item(item(8, own("lite.office.print"), "ui/printer")));
    }
    rows.extend([Entry::Item(item(6, format!("{}…", t("plugin.impress.layout.title")), "ui/pencil").disabled(file)), Entry::Separator, Entry::Item(item(5, own("plugin.impress.toolbar.deleteDeck"), "ui/trash").disabled(!file))]);
    let r = me.face.as_ref().map_or(R::default(), |f| f.strip());
    me.sh.menu(cx, rows, r, tag::DOCUMENTS);
}

// ---------- Time and painting ----------

pub fn tick(me: &mut Impress, cx: &mut Cx<Impress>) {
    if me.show.is_some() {
        return;
    }
    let Some(f) = &mut me.face else { return };
    let dt = f.last.elapsed().as_secs_f32();
    f.last = Instant::now();
    if f.loom.tick(dt) {
        for r in f.loom.dirty() {
            cx.mark_area(me.sh.id, r);
        }
    }
    if let Some((i, since)) = f.s.ask {
        if let Some(p) = me.d.path.as_ref().filter(|_| !me.d.dirty()) {
            f.s.ask = None;
            ask(&tf("lite.impress.fillPrompt", &[("number", &(i + 1).to_string()), ("id", &p.to_string_lossy())]));
        } else if since.elapsed().as_secs() > 60 {
            // It was not saved after all.
            f.s.ask = None;
        }
    }
    let now = f.clock.total().as_secs();
    if f.clock.running() && now != f.second {
        f.second = now;
        if let Some(r) = f.loom.area("time") {
            cx.mark_area(me.sh.id, r);
        }
    }
}

/// What is said over the thread: when the deck was saved.
fn say(me: &Impress) -> String {
    match me.saved_at.filter(|_| !me.d.dirty() && !me.sh.home) {
        Some(at) => tf("plugin.impress.state.saved", &[("time", &lite_office::files::local_time(at, "%H:%M"))]),
        None => String::new(),
    }
}

pub fn paint(me: &mut Impress, cv: &mut Canvas) {
    let title = if me.sh.home { t(me.sh.kind.title).to_string() } else { format!("{}{}", me.title(), if me.d.dirty() { " \u{2022}" } else { "" }) };
    let say = say(me);
    let Some(mut f) = me.face.take() else { return };
    let fogs = if waits(me, &f.s) {
        let p = me.page;
        let ways = vec![(tf("lite.fog.writes", &[("name", &f.s.who)]), Tap::Fill), (t("lite.fog.remove").to_string(), Tap::Remove)];
        // Its own colour behind it, as far as that goes.
        let ground = edges(me, &mut f.s, true)[0];
        vec![Fog { id: EMPTY, at: vec![p], ground, hue: PINK, say: t("lite.fog.slide").to_string(), ways, inside: true }]
    } else {
        Vec::new()
    };
    f.loom.fogs(fogs);
    let Face { loom, text, s, clock, .. } = &mut *f;
    loom.paint(cv, text, &title, &say, |id, p| draw(me, s, clock, id, p));
    if let Some(since) = me.sh.busy {
        let k = f.k();
        feedback::spinner(cv, me.sh.w - 44.0 * k, 44.0 * k, 18.0, feedback::spinner_angle(since.elapsed()), f.loom.look.ink());
    }
    // The parts of the app ask whether there is a board.
    me.face = Some(f);
    let (acts, look) = (view::actions(me), view::look(me));
    let tools = view::tools(me, &look);
    me.sh.paint_over(cv, &acts, &tools);
}

fn draw(me: &mut Impress, f: &mut Shows, clock: &Clock, id: &str, p: &mut Pen<Tap>) {
    match id {
        "slide" => draw_slide(me, f, p),
        "deck" => draw_deck(me, p),
        "notes" => {
            p.title(t("plugin.impress.inspector.speakerNotes"), &format!("{} / {}", me.at + 1, me.d.st.slides.len()));
            p.window(|cv, _| {
                let r = me.lay_notes;
                clipped(cv, r, |cv| me.notes.paint(cv, &mut me.sh.text, t("plugin.impress.slide.addText")));
            });
        }
        "time" => draw_time(me, clock, p),
        "make" => draw_make(p),
        "recent" => {
            let (r, skipped) = (f.recent, f.skipped);
            p.window(|cv, _| {
                zoomed(cv, (r.0, r.1 - skipped), 1.0, |cv| {
                    let sh = &mut me.sh;
                    sh.start.paint(cv, &mut sh.text, &sh.kind, |_| 0.0);
                });
            });
        }
        "new" => {
            p.title(t("plugin.impress.toolbar.newDeck"), "");
            p.round(Mark::Icon("ui/plus"), t("plugin.impress.toolbar.newDeck"), Tap::Do(Act::New));
        }
        _ => {
            p.title(t("lite.office.open"), "");
            p.round(Mark::Icon("ui/folder-open"), t("lite.office.open"), Tap::Do(Act::Open));
        }
    }
}

/// How high the rows of small words `v` get.
fn rows_of(p: &Pen<Tap>, v: &[(&str, bool, Tap)]) -> f32 {
    let (mut x, mut rows) = (0.0, 1.0);
    for c in v {
        let w = (p.text.width(c.0, 15.0, Weight::Regular) + 26.0).min(p.inner());
        if x > 0.0 && x + w > p.inner() {
            (x, rows) = (0.0, rows + 1.0);
        }
        x += w + 7.0;
    }
    rows * 39.0
}

/// The colors of the slide at its left and right edges, or at the upper and lower ones.
fn edges(me: &mut Impress, f: &mut Shows, sides: bool) -> [Color; 2] {
    let mut h = DefaultHasher::new();
    (view::stamp(me.slide(), &me.d.st.theme, 0), sides).hash(&mut h);
    let key = h.finish();
    if let Some((k, c)) = &f.edges {
        if *k == key {
            return *c;
        }
    }
    let (w, h) = (64u32, 36u32);
    let ground = lite_ui::theme::current().color("palette.panel");
    let Some(mut pm) = Pixmap::new(w, h) else { return [ground; 2] };
    let mut c = Canvas::new(pm.as_mut(), 0, 0, w, h);
    me.stage.missed = false;
    me.stage.paint(&mut c, &mut me.sh.text, &me.d.st, me.at, &me.d.pictures, (0.0, 0.0, w as f32, h as f32), &Show::default());
    let mean = |xs: std::ops::Range<u32>, ys: std::ops::Range<u32>| {
        let (mut sum, mut n) = ([0.0f32; 3], 0.0f32);
        let (mut low, mut high) = ([255u8; 3], [0u8; 3]);
        for p in ys.flat_map(|y| xs.clone().map(move |x| (x, y))).filter_map(|(x, y)| pm.pixel(x, y)) {
            for (i, v) in [p.red(), p.green(), p.blue()].into_iter().enumerate() {
                sum[i] += f32::from(v);
                (low[i], high[i]) = (low[i].min(v), high[i].max(v));
            }
            n += 255.0;
        }
        // Shades or a picture there: one color would show where the slide ends.
        if low.iter().zip(high).any(|(l, h)| h.saturating_sub(*l) > 3) {
            return None;
        }
        Color::from_rgba(sum[0] / n, sum[1] / n, sum[2] / n, 1.0)
    };
    let c = if sides { [mean(0..1, 0..h), mean(w - 1..w, 0..h)] } else { [mean(0..w, 0..1), mean(0..w, h - 1..h)] };
    let c = if let [Some(a), Some(b)] = c { [a, b] } else { [ground; 2] };
    // Again when its pictures are there.
    f.edges = Some((if me.stage.missed { !key } else { key }, c));
    c
}

/// What can be put on a slide.
fn things() -> Vec<(&'static str, bool, Tap)> {
    let all = ["insert.picture", "insert.text", "insert.table", "object.rect", "object.ellipse", "object.line", "object.arrow"];
    all.iter().zip([0, 2, 1, 3, 4, 5, 6]).map(|(k, id)| (tn("plugin.impress", k), false, Tap::Menu(tag::INSERT, id))).collect()
}

/// What goes on the slide; all the tools are one touch further.
fn draw_make(p: &mut Pen<Tap>) {
    p.title(t("plugin.impress.toolbar.insert"), "");
    let all = things();
    let room = p.h - p.y - p.pad - 46.0;
    let n = (1..=all.len()).rev().find(|n| rows_of(p, &all[..*n]) <= room.max(39.0)).unwrap_or(1);
    p.chips(&all[..n], false);
    p.round(Mark::Icon("ui/pencil"), t("plugin.impress.toolbar.inspector"), Tap::More("slide"));
}

fn draw_slide(me: &mut Impress, f: &mut Shows, p: &mut Pen<Tap>) {
    if p.big {
        p.window(|cv, _| {
            let look = view::look(me);
            let tools = view::tools(me, &look);
            let sh = &mut me.sh;
            let (over, more) = (sh.fx.current(), sh.fx.current() == Some(Part::ToolMore));
            sh.tools.paint(cv, &mut sh.text, &tools, |a| f32::from(over == Some(Part::Tool(a))), f32::from(more));
        });
        // What can be put on it; behind one word where there is no room for all.
        let more = format!("{}…", t("plugin.impress.toolbar.insert"));
        let all = things();
        let few = [all[0], all[1], (more.as_str(), false, Tap::Do(Act::Insert))];
        let v: &[(&str, bool, Tap)] = if rows_of(p, &all) < 40.0 { &all } else if rows_of(p, &few) < 40.0 { &few } else { &few[2..] };
        p.chips(v, true);
    } else {
        // The widget goes on with the slide where that ends.
        let (a, q) = (me.lay_stage, me.page);
        let sides = q.0 - a.0 >= q.1 - a.1;
        let mut c = edges(me, f, sides);
        if q.0 > a.0 && q.1 > a.1 {
            // It goes all around: one color.
            c[0] = lite_ui::color::mix(c[0], c[1], 0.5);
            c[1] = c[0];
        }
        let round = RADIUS * a.2 / p.w;
        p.window(|cv, _| {
            for (i, c) in c.into_iter().enumerate() {
                let (w, h) = if sides { ((a.2 / 2.0).round(), a.3) } else { (a.2, (a.3 / 2.0).round()) };
                let half = (a.0 + if sides { i as f32 * w } else { 0.0 }, a.1 + if sides { 0.0 } else { i as f32 * h }, w, h);
                clipped(cv, half, |cv| fill_rrect(cv, a.0, a.1, a.2, a.3, round, c));
            }
        });
    }
    p.window(|cv, _| clipped(cv, me.lay_stage, |cv| view::paint_stage(me, cv)));
}

fn draw_deck(me: &mut Impress, p: &mut Pen<Tap>) {
    let (n, at) = (me.d.st.slides.len(), me.at);
    let count = format!("{} / {n}", at + 1);
    if !p.big {
        p.window(|cv, _| view::paint_strip(me, cv));
        let x = p.w - p.pad - 23.0;
        let ink = p.skin.muted;
        if p.h > 100.0 {
            p.text.draw_center(p.cv, &count, x, baseline(p.pad, 20.0, 15.0), 15.0, Weight::Regular, ink);
        }
        return p.round(Mark::Icon("ui/plus"), t("plugin.impress.ops.addSlide"), Tap::Do(Act::AddSlide));
    }
    p.title(&lite_ui::i18n::tp("plugin.impress.info.slides", n as i64, &[]), "");
    p.window(|cv, _| view::paint_strip(me, cv));
    // What the slide and the deck are like, beside the slides.
    let from = p.pad + p.inner() * SLIDES + 8.0;
    p.w += from - p.pad;
    p.pad = from;
    let end = p.h - 18.0;
    p.y += 2.0;
    let s = me.slide();
    let mut ops = vec![(t("plugin.impress.ops.addSlide"), false, Tap::Do(Act::AddSlide)), (t("plugin.impress.object.duplicate"), false, Tap::Do(Act::CopySlide))];
    if at > 0 {
        ops.push((t("plugin.impress.ops.moveUp"), false, Tap::Menu(tag::SLIDE, 2)));
    }
    if at + 1 < n {
        ops.push((t("plugin.impress.ops.moveDown"), false, Tap::Menu(tag::SLIDE, 3)));
    }
    if let Some(m) = &s.more {
        ops.push((t("lite.office.hideSlide"), m.hidden, Tap::Menu(tag::SLIDE, 5)));
    }
    if n > 1 {
        ops.push((t("plugin.impress.ops.deleteSlide"), false, Tap::Do(Act::DropSlide)));
    }
    p.chips(&ops, false);
    let group = |p: &mut Pen<Tap>, name: &str, v: &[(&str, bool, Tap)], whole: Tap| {
        let high = rows_of(p, v);
        // All of them, or a menu where there is no room.
        let now: Vec<_> = v.iter().filter(|c| c.1).map(|c| (c.0, true, whole)).collect();
        let v = if p.y + 32.0 + high <= end { v } else { &now };
        if v.is_empty() || p.y + 32.0 + rows_of(p, v) > end + 8.0 {
            return;
        }
        p.y += 5.0;
        p.title(name, "");
        p.chips(v, false);
    };
    let looks: Vec<(String, bool)> = match &me.d.st.design {
        Some(d) => {
            let now = s.more.as_ref().map(|m| m.look);
            let many = d.looks.iter().any(|l| l.part != d.looks[0].part && l.name.contains('\u{1f}'));
            d.looks.iter().enumerate().map(|(i, l)| (view::look_label(l, many), Some(i) == now)).collect()
        }
        None => spec::LAYOUTS.iter().map(|l| (view::layout_label(l).to_string(), *l == s.base.layout)).collect(),
    };
    let v: Vec<(&str, bool, Tap)> = looks.iter().enumerate().map(|(i, l)| (l.0.as_str(), l.1, Tap::Menu(tag::LAYOUT, i as u32))).collect();
    group(p, t("plugin.impress.inspector.layout"), &v, Tap::Do(Act::Layout));
    if s.more.is_none() {
        let v: Vec<(&str, bool, Tap)> = spec::THEMES.iter().enumerate().map(|(i, l)| (tn("plugin.impress.theme", l), *l == me.d.st.theme, Tap::Menu(tag::THEME, i as u32))).collect();
        group(p, t("plugin.impress.toolbar.theme"), &v, Tap::Do(Act::Theme));
    }
    let mut v: Vec<(&str, bool, Tap)> = input::TRANSITIONS.iter().enumerate().map(|(i, l)| (tn("plugin.impress.transition", l), *l == s.base.transition, Tap::Menu(tag::TRANSITION, i as u32))).collect();
    group(p, t("plugin.impress.inspector.transition"), &v, Tap::Do(Act::Transition));
    v.clear();
    if s.more.is_none() {
        v.push((t("plugin.impress.reveal.bullets"), s.base.reveal == "bullets", Tap::Do(Act::Reveal)));
    }
    v.push((t("plugin.impress.inspector.applyAllLabel"), false, Tap::Do(Act::ApplyAll)));
    if p.y + 4.0 + rows_of(p, &v) <= end + 8.0 {
        p.y += 4.0;
        p.chips(&v, false);
    }
}

/// What a slide is called: its title, else the first words on it.
fn called(s: &DeckSlide) -> &str {
    let first = |t: &'_ str| t.lines().map(str::trim).find(|l| !l.is_empty()).map(str::len);
    let line = |t| first(t).and_then(|_| t.lines().map(str::trim).find(|l| !l.is_empty()));
    line(&s.base.title).or_else(|| s.elements.iter().find_map(|e| line(&e.text))).or_else(|| line(&s.base.body)).unwrap_or("")
}

fn draw_time(me: &mut Impress, clock: &Clock, p: &mut Pen<Tap>) {
    let name = t("lite.impress.rehearsal");
    let about = tf("lite.impress.about", &[("count", &rehearse::minutes(&me.d.st.slides).to_string())]);
    let mark = if clock.running() { Mark::Pause } else { Mark::Play };
    p.title(name, "");
    p.number(&rehearse::written(clock.total()));
    if !p.big {
        p.foot(&about, 54.0);
        return p.round(mark, name, Tap::Clock);
    }
    p.words(&about, 15.0, 0.0);
    p.y += 10.0;
    let mut v = vec![(t("plugin.impress.toolbar.present"), false, Tap::Present(true)), (t("lite.impress.fromHere"), false, Tap::Present(false))];
    if clock.begun() {
        v.push((t("lite.impress.again"), false, Tap::Zero));
    }
    p.chips(&v, false);
    p.y += 8.0;
    // The slides with the time each had, or is likely to take. The one shown is always there.
    let slides = &me.d.st.slides;
    let room = ((p.h - p.y - p.pad - 52.0) / 34.0).floor().max(1.0) as usize;
    let from = (me.at + 1).saturating_sub(room).min(slides.len().saturating_sub(room));
    for (i, s) in slides.iter().enumerate().skip(from).take(room) {
        let had = clock.of(i);
        let time = if clock.begun() { rehearse::written(had) } else { rehearse::written(rehearse::likely(s)) };
        let r = (p.pad - 6.0, p.y, p.inner() + 12.0, 32.0);
        let on = i == me.at;
        if on {
            fill_rrect(p.cv, r.0, r.1, r.2, r.3, 10.0, p.skin.line);
        }
        let base = baseline(p.y, 32.0, 16.0);
        let (ink, muted) = (p.skin.ink, p.skin.muted);
        let wide = p.text.width(&time, 15.0, Weight::Regular);
        let label = format!("{}  {}", i + 1, called(s));
        p.text.draw_fit(p.cv, &label, p.pad, base, 16.0, Weight::Regular, if on { ink } else { muted }, p.inner() - wide - 12.0);
        p.text.draw_right(p.cv, &time, p.pad + p.inner(), base, 15.0, Weight::Regular, if had.as_secs() > 0 { ink } else { muted });
        p.hit(r, &label, on, Tap::Turn(i));
        p.y += 34.0;
    }
    p.round(mark, name, Tap::Clock);
}
