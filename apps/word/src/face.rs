//! Word's other face, in the experimental session (docs/boards.md): the paper has the window;
//! the outline, the look, what goes into the text and the assistant come beside the words
//! that are touched. A heading at the end without a text waits in fog for one. The page, the panels, the find bar, the menus and the dialogs are the
//! program's own, in the places the board gives them. The points of the thread are the
//! document's own undo history, after the shelf of the recent documents.

use std::time::Instant;

use lite_office::shell::Ev;
use lite_office::start;
use lite_ui::app::{App as _, Cx, Pointer, BTN_LEFT};
use lite_ui::canvas::{clipped, fill_rect, fill_rrect};
use lite_ui::i18n;
use lite_ui::keys::code;
use lite_ui::loom::{Fog, Grow, Knot, Look, Loom, Mark, Out, Pen, Place, Tile, AMBER, BLUE, CORAL, GREEN, PINK, TEAL, VIOLET};
use lite_ui::text::baseline;
use lite_ui::tiny_skia::Color;
use lite_ui::top::Top;
use lite_ui::{icon, inside, theme, Canvas, Key, Text, Weight, R};
use serde_json::json;
use wordcraft_engine::Session;

use crate::{input, t, tag, view, Act, Pane, Word, FULL, STORE};

/// The session that has this face says so.
const ASKED: &str = "LITE_LOOM";
/// The find bar stands this far from the edges of the paper.
const EDGE: f32 = 8.0;
/// Over the first card of the shelf, and over the first line of a text.
const OVER: f32 = 22.0;
const FIRST: f32 = 44.0;
/// The least and the most size the slider gives, in points.
const SIZES: (f32, f32) = (8.0, 72.0);
/// A serif, a sans and a typewriter that every document can count on.
const FACES: [&str; 3] = ["Source Sans 3", "Source Serif 4", "JetBrains Mono"];
/// A tool's name over its rows, and the height of a row of small words.
const HEAD: f32 = 42.0;
const CHIPS: f32 = 39.0;
/// The fog under the last heading, and how many lines it stands for.
const END: u32 = 1;
const LINES: usize = 4;
/// The height of such a line, in points of the page.
const LINE: f32 = 20.0;

const PAGE: Place = [0.0, 0.0, 3.0, 4.0];
const SIDE: Place = [3.0, 0.0, 2.0, 4.0];

const TILES: [Tile; 5] = [
    Tile::main("page", [0.0, 0.0, 4.0, 4.0], AMBER),
    Tile::tool("outl", [4.0, 0.0, 1.0, 1.0], BLUE).grows(Grow::Places(&[("outl", SIDE), ("page", PAGE)])),
    Tile::tool("look", [4.0, 1.0, 1.0, 1.0], PINK).grows(Grow::Places(&[("look", SIDE), ("page", PAGE)])),
    Tile::tool("ins", [4.0, 2.0, 1.0, 0.88], GREEN).grows(Grow::Places(&[("ins", [3.0, 0.0, 2.0, 2.4]), ("page", PAGE), ("outl", [3.0, 2.4, 1.0, 1.6]), ("look", [4.0, 2.4, 1.0, 1.6])])),
    Tile::tool("ai", [4.0, 2.88, 1.0, 1.12], VIOLET).filled().calm().grows(Grow::Places(&[("ai", SIDE), ("page", PAGE)])),
];

/// The recent documents, and what begins a new one.
const SHELF: [Tile; 3] = [
    Tile::main("shelf", [0.0, 0.0, 4.0, 4.0], BLUE),
    Tile::tool("new", [4.0, 0.0, 1.0, 1.9], AMBER).filled().stays(),
    Tile::tool("open", [4.0, 2.4, 1.0, 1.1], GREEN).stays(),
];

/// What can be touched on a widget.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Touch {
    Do(Act),
    /// An item of one of the menus, by the menu's tag.
    Item(u32, u32),
    Heading(usize),
    /// A face for the selection, or for all the text.
    Face(usize),
    Size,
    Zoom,
    Today,
    /// A header or a footer on the page that shows.
    Head(bool),
    /// The assistant is asked for proposals; one is chosen; the chosen ones are applied.
    Propose,
    Pick(u32),
    Apply,
    /// The heading that waits: the assistant writes it, or the person does.
    Fill,
    Mine,
}

/// What the widgets showed when they were painted.
#[derive(Clone, Copy, Default, PartialEq)]
struct Seen {
    dirty: bool,
    words: usize,
    heading: Option<usize>,
    chosen: bool,
    threads: usize,
    waits: bool,
}

pub struct Face {
    pub loom: Loom<Touch>,
    text: Text,
    last: Instant,
    seen: Seen,
    past: Past,
    /// Where the last touch was: what it opens hangs from there.
    touched: (f32, f32),
    /// Where the undo history stood when the size began to slide.
    slides: Option<u64>,
    /// The proposals chosen to be applied.
    picked: Vec<u32>,
    /// What the start page has over its cards.
    cut: f32,
    /// The document of the shelf under the pointer.
    over: Option<start::Hit>,
    /// The heading at the end that has no text yet, and those that are not asked about.
    end: Option<(usize, String)>,
    mine: Vec<String>,
    /// Where its text would be, on the screen.
    room: R,
    /// The assistant's name.
    who: String,
}

/// The undo history as points of the thread. The steps undone are kept by name here: the
/// history itself only tells the next one.
#[derive(Default)]
struct Past {
    depth: usize,
    /// The names of the steps done (the newest hundred) and of those undone.
    done: Vec<String>,
    undone: Vec<String>,
    /// Where each point ends, in steps.
    ends: Vec<usize>,
    points: Vec<(&'static str, u32)>,
}

impl Past {
    /// Reads where the history stands; whether the points are others.
    fn read(&mut self, s: &Session) -> bool {
        let depth = s.undo_depth();
        let done: Vec<String> = s.undo_history().into_iter().rev().map(String::from).collect();
        if depth == self.depth && done == self.done && s.can_redo() == !self.undone.is_empty() {
            return false;
        }
        if !s.can_redo() {
            self.undone.clear();
        } else if depth < self.depth {
            let from = self.done.len().saturating_sub(self.depth - depth);
            self.undone.splice(..0, self.done.drain(from..));
        } else {
            self.undone.drain(..(depth - self.depth).min(self.undone.len()));
        }
        (self.depth, self.done) = (depth, done);
        // The same thing done again and again is one point.
        let base = depth - self.done.len();
        (self.ends, self.points) = (vec![base], Vec::new());
        for (i, s) in self.done.iter().chain(&self.undone).enumerate() {
            let p = called(s);
            if self.points.last() == Some(&p) {
                *self.ends.last_mut().unwrap() = base + i + 1;
            } else {
                self.points.push(p);
                self.ends.push(base + i + 1);
            }
        }
        true
    }

    /// The point the document is at: 0 is the document as it was opened.
    fn at(&self) -> usize {
        self.ends.iter().position(|e| *e >= self.depth).unwrap_or(0)
    }
}

/// The name and the colour of a step, by WordCraft's label.
fn called(label: &str) -> (&'static str, u32) {
    match label {
        "Typing" | "New Paragraph" | "Line Break" | "Tab" | "Shift+Tab" | "Backspace" | "Delete" | "Delete Previous Word" | "Delete Next Word" => ("lite.word.text", AMBER),
        crate::doc::FOLLOWED => ("lite.word.assistant", VIOLET),
        "Bold" => ("plugin.word.toolbar.bold", PINK),
        "Italic" => ("plugin.word.toolbar.italic", PINK),
        "Underline" => ("plugin.word.toolbar.underline", PINK),
        "Strikethrough" => ("plugin.word.toolbar.strike", PINK),
        "Font" => ("plugin.word.toolbar.font", PINK),
        "Font Size" => ("plugin.word.toolbar.size", PINK),
        "Font Color" => ("plugin.word.toolbar.color", PINK),
        "Text Highlight Color" => ("plugin.word.toolbar.highlight", PINK),
        "Clear All Formatting" => ("plugin.word.toolbar.clear", PINK),
        "Apply Style" | "Normal Style" | "Heading 1" | "Heading 2" | "Heading 3" => ("plugin.word.toolbar.style", PINK),
        "Align Left" => ("plugin.word.toolbar.alignLeft", PINK),
        "Center" => ("plugin.word.toolbar.alignCenter", PINK),
        "Align Right" => ("plugin.word.toolbar.alignRight", PINK),
        "Justify" => ("plugin.word.toolbar.justify", PINK),
        "Bullets" => ("plugin.word.toolbar.bulletList", TEAL),
        "Numbering" => ("plugin.word.toolbar.numberedList", TEAL),
        "Design" => ("plugin.word.toolbar.design", PINK),
        "Table" | "Insert Above" | "Insert Below" | "Insert Left" | "Insert Right" | "Delete Rows" | "Delete Columns" => ("lite.word.table", GREEN),
        "Pictures" => ("lite.word.picture", GREEN),
        "Link" => ("plugin.word.toolbar.link", GREEN),
        "Insert Footnote" => ("plugin.word.ctx.footnote", GREEN),
        "Insert Endnote" => ("plugin.word.ctx.endnote", GREEN),
        "Page Number" => ("lite.office.pageNumber", GREEN),
        "Header" | "Footer" | "Close Header and Footer" => ("plugin.word.design.header", GREEN),
        "New Comment" | "Reply" | "Edit Comment" | "Resolve" => ("plugin.word.comments.title", VIOLET),
        "Cut" => ("lite.office.cut", CORAL),
        "Paste" => ("lite.office.paste", AMBER),
        "Replace" | "Replace All" => ("plugin.word.ctx.find", BLUE),
        _ => ("plugin.word.toolbar.format", PINK),
    }
}

/// Where a size stands on the slider: each step as large to the eye as the one before.
fn part_of(size: f32) -> f32 {
    ((size / SIZES.0).ln() / (SIZES.1 / SIZES.0).ln()).clamp(0.0, 1.0)
}

fn size_at(part: f32) -> f32 {
    (SIZES.0 * (SIZES.1 / SIZES.0).powf(part.clamp(0.0, 1.0))).round()
}

impl Face {
    pub fn wanted() -> Option<Face> {
        std::env::var_os(ASKED).filter(|v| v == "1")?;
        let look = Look::load();
        look.dress(BLUE);
        Some(Face { loom: Loom::new(look).with_all(), text: Text::new(), last: Instant::now(), seen: Seen::default(), past: Past::default(), touched: (0.0, 0.0), slides: None, picked: Vec::new(), cut: 0.0, over: None, end: None, mine: Vec::new(), room: (0.0, 0.0, 0.0, 0.0), who: lite_ui::loom::assistant() })
    }

    /// The board's scale: a widget's edges are 18 of its units.
    fn unit(&self, id: &str) -> f32 {
        match (self.loom.area(id), self.loom.body(id, 0.0)) {
            (Some(a), Some(b)) => (b.0 - a.0) / 18.0,
            _ => 1.0,
        }
    }

}

/// How many rows small words take, as [`Pen::chips`] puts them.
fn rows(text: &Text, v: &[(&str, bool, Touch)], w: f32) -> usize {
    let _own = theme::unscaled();
    let (mut n, mut x) = (1, 0.0);
    for c in v {
        let cw = (text.width(c.0, 15.0, Weight::Regular) + 26.0).min(w);
        if x > 0.0 && x + cw > w {
            n += 1;
            x = 0.0;
        }
        x += cw + 7.0;
    }
    n
}

type Chips = Vec<(&'static str, bool, Touch)>;

/// What is done with the document as a whole.
fn paper_chips(me: &Word) -> Chips {
    let (dirty, file) = (me.d.dirty(), me.d.path.is_some());
    let mut v = vec![(t("lite.office.save"), dirty, Touch::Do(Act::Save)), (t("lite.office.saveAs"), false, Touch::Do(Act::SaveAs))];
    if !file {
        v.push((t("plugin.word.toolbar.titleLabel"), false, Touch::Item(tag::DOCUMENTS, 6)));
    }
    v.push((t("plugin.word.ctx.find"), me.find.open, Touch::Do(Act::Find)));
    v.push((t("plugin.word.view.preview"), me.preview.is_some(), Touch::Do(Act::Preview)));
    v.push((t("plugin.word.toolbar.export"), false, Touch::Do(Act::Export)));
    if lite_core::print::available() {
        v.push((t("lite.office.print"), false, Touch::Do(Act::Print)));
    }
    v.push((t("plugin.word.view.label"), false, Touch::Zoom));
    if file {
        v.push((t("plugin.word.toolbar.deleteDocument"), false, Touch::Do(Act::Delete)));
    }
    v
}

/// What goes into the text, the first ones on the small widget too.
fn insert_chips(me: &Word) -> Chips {
    let mut v = vec![(t("lite.word.picture"), false, Touch::Do(Act::Image))];
    if !me.look.table {
        v.push((t("lite.word.table"), false, Touch::Do(Act::Table)));
    }
    v.push((t("plugin.word.toolbar.link"), false, Touch::Do(Act::Link)));
    v.push((t("plugin.word.design.date"), false, Touch::Today));
    if !me.in_head {
        v.push((t("plugin.word.ctx.footnote"), false, Touch::Do(Act::Footnote)));
    }
    v
}

fn more_chips(me: &Word) -> Chips {
    if me.in_head {
        return vec![(t("lite.office.pageNumber"), false, Touch::Item(tag::CONTEXT, 12)), (t("lite.office.closeHeader"), true, Touch::Item(tag::CONTEXT, 13))];
    }
    let mut v = vec![(t("plugin.word.ctx.endnote"), false, Touch::Item(tag::CONTEXT, 6))];
    if !me.d.s.sel.is_collapsed() {
        v.push((t("plugin.word.ctx.comment"), false, Touch::Do(Act::Comment)));
    }
    if !me.look.table {
        // Its name comes with the key.
        let s = t("plugin.word.toolbar.pageBreak");
        v.push((s.split(['(', '（']).next().unwrap_or(s).trim(), false, Touch::Do(Act::Break)));
    }
    v.extend([(t("lite.office.editHeader"), false, Touch::Head(true)), (t("lite.office.editFooter"), false, Touch::Head(false))]);
    v
}

fn ask_chips(me: &Word) -> Chips {
    let sel = !me.d.s.sel.is_collapsed();
    let asks = input::asks().enumerate().filter(|(_, (_, needs))| sel || !needs).map(|(i, (name, _))| (name, false, Touch::Item(tag::AI, i as u32)));
    std::iter::once((t("lite.word.proposals"), true, Touch::Propose)).chain(asks).collect()
}

/// What the assistant proposes: its comments that are not dealt with yet.
fn proposals(me: &Word) -> Vec<(u32, &str)> {
    me.threads.iter().filter(|th| !th.resolved && th.head.author == crate::mcp::AI_AUTHOR).map(|th| (th.head.id, th.head.text.as_str())).collect()
}

/// The heading the caret is under.
fn heading(me: &Word) -> Option<usize> {
    let at = *me.d.s.sel.focus.path.0.first()?;
    me.outline.iter().rposition(|h| h.0 <= at as usize).filter(|_| me.d.in_body())
}

fn seen(me: &Word) -> Seen {
    Seen { dirty: me.d.dirty(), words: me.words, heading: heading(me), chosen: !me.d.s.sel.is_collapsed(), threads: me.threads.iter().filter(|t| !t.resolved).count(), waits: me.face.as_ref().is_some_and(|f| f.end.is_some()) }
}

// ---------- Places ----------

/// Gives the board, the page, the panels and the find bar their places.
pub fn place(me: &mut Word) {
    let (w, h) = (me.sh.w, me.sh.h);
    // What pops up is placed by the shell; the rest of it does not show.
    me.sh.layout(&[], &[]);
    me.sh.top = Top::default();
    let nowhere = (0.0, 0.0, 0.0, 0.0);
    me.sh.lay = lite_office::shell::Lay { compact: me.sh.lay.compact, title: nowhere, format: nowhere, body: (0.0, 0.0, w, h), status: nowhere };
    me.parts.clear();
    let home = me.sh.home;
    let Some(f) = &mut me.face else { return };
    f.loom.paper = !home;
    f.loom.set(if home { &SHELF } else { &TILES });
    f.loom.resize(w, h);
    me.sh.lay.status = f.loom.say_area();
    (me.lay_page, me.lay_outline, me.lay_comments, me.lay_find) = (nowhere, nowhere, nowhere, nowhere);
    knots(me);
    if home {
        let Some(f) = &mut me.face else { return };
        if let Some(r) = f.loom.area("shelf") {
            // The start page begins with the window's top and a title: they are cut away.
            for _ in 0..2 {
                me.sh.start.layout(&me.sh.text, &me.sh.kind, r.2, r.3 + f.cut);
                f.cut = if me.sh.start.docs.is_empty() { lite_ui::top::H } else { me.sh.start.file(0).1 + me.sh.start.scroll.offset() - OVER };
            }
        }
        return;
    }
    let Some(f) = &me.face else { return };
    let at = |id: &str| f.loom.area(id).unwrap_or(nowhere);
    (me.sh.lay.format, me.sh.lay.title) = (at("look"), at("outl"));
    let grown = f.loom.grown();
    let paper = at("page");
    // The pages stay clear of the round corners: a scroll moves their pixels as they are.
    let round = (lite_ui::loom::RADIUS * f.unit("page")).ceil();
    // The panels begin with a head of their own: the widget's name stands for it.
    let panel = |id: &str, head: f32, foot: f32| {
        let (s, r) = (f.unit(id), f.loom.body(id, head).unwrap_or(nowhere));
        (r.0 - 12.0, r.1 - view::PANE_HEAD, r.2 + 24.0, (r.3 - foot * s).max(0.0) + view::PANE_HEAD)
    };
    let inner = |id: &str| f.loom.body(id, 0.0).map_or(100.0, |r| r.2 / f.unit(id)) - 4.0;
    let (mut outline, mut comments) = (nowhere, nowhere);
    match grown {
        Some("outl") => outline = panel("outl", HEAD, rows(&f.text, &paper_chips(me), inner("outl")) as f32 * CHIPS + 8.0),
        Some("ai") => comments = panel("ai", HEAD + rows(&f.text, &ask_chips(me), inner("ai")) as f32 * CHIPS + 36.0, 0.0),
        _ => {}
    }
    (me.outline_on, me.comments_on) = (outline.2 > 0.0, comments.2 > 0.0);
    (me.lay_outline, me.lay_comments) = (outline, comments);
    let find = view::place_find(me, lite_ui::geom::inflate(paper, -EDGE));
    let find = if find > 0.0 { find + EDGE } else { 0.0 };
    let top = (paper.1 + find).ceil();
    me.lay_page = (paper.0 + round, top, (paper.2 - 2.0 * round).max(0.0), ((paper.1 + paper.3).floor() - top).max(0.0));
    if crate::rule::shows(me) {
        let (r, k) = (me.lay_page, lite_ui::ruler::SIZE);
        me.lay_page = (r.0 + k, r.1 + k, r.2 - k, r.3 - k);
    }
}

/// The points of the thread: the shelf, the document, what was done to it.
fn knots(me: &mut Word) -> bool {
    let (title, home) = (me.title(), me.sh.home);
    let others = other(me).into_iter().map(|r| r.1).collect();
    let Some(f) = &mut me.face else { return false };
    let new = f.past.read(&me.d.s);
    let mut v = vec![Knot { name: t("plugin.word.toolbar.documents").into(), hue: GREEN }, Knot { name: title, hue: BLUE }];
    v.extend(f.past.points.iter().map(|(name, hue)| Knot { name: t(name).into(), hue: *hue }));
    f.loom.knots(v, if home { 0 } else { f.past.at() + 1 });
    if new || home {
        f.loom.others(others);
    }
    new
}

/// The other documents one can go to from this one.
fn other(me: &Word) -> Vec<(std::path::PathBuf, String)> {
    STORE.recent().into_iter().map(|r| (r.path, r.title)).filter(|r| me.d.path.as_ref() != Some(&r.0)).take(4).collect()
}

/// The heading the document ends with, when there is no text under it but under others:
/// its block, its words.
fn unwritten(doc: &wordcraft_doc::Document, outline: &[(usize, u8, String)]) -> Option<(usize, String)> {
    let (at, level, name) = outline.last().filter(|_| outline.len() > 2)?;
    let bare = |from: usize, to: usize| doc.body[from + 1..to].iter().all(|b| b.as_para().is_some_and(|p| p.objects.is_empty() && p.plain_text().trim().is_empty()));
    // A line of a list of headings is not one that waits: the one before has its text.
    let before = outline[..outline.len() - 1].iter().rev().find(|h| h.1 <= *level)?;
    (bare(*at, doc.body.len()) && !bare(before.0, *at)).then(|| (*at, name.clone()))
}

/// Whether a heading waits for its text; not while one writes there.
fn waits(me: &mut Word) {
    let here = me.d.s.sel.focus.path.0.first().map(|b| *b as usize);
    let end = unwritten(&me.d.s.doc, &me.outline).filter(|e| me.preview.is_none() && me.d.in_body() && !(me.d.s.sel.is_collapsed() && here > Some(e.0)));
    if let Some(f) = &mut me.face {
        f.end = end.filter(|e| !f.mine.contains(&e.1));
    }
}

/// After the pointer or a key did something in the text: the tools stand beside the words
/// that were pressed, and go when one writes.
pub fn beside(me: &mut Word, cx: &mut Cx<Word>, ev: Option<Pointer>) {
    if me.face.is_none() || me.sh.home || me.sh.popup.is_some() {
        return;
    }
    if !matches!(ev, None | Some(Pointer::Release { button: BTN_LEFT, .. } | Pointer::Scroll { .. })) {
        return;
    }
    let press = matches!(ev, Some(Pointer::Release { .. })) && me.preview.is_none() && me.drag.is_none() && inside(me.lay_page, me.sh.pointer.0, me.sh.pointer.1);
    let place = me.lay.caret_on(&me.d.s.sel.focus, me.d.s.page_hint).filter(|_| press).and_then(|c| {
        // Beside the column of the text, at the line of the caret.
        let (b, r) = (me.lay.pages.get(c.page)?.body, me.view.rect_to_screen(c.page, [0.0, c.top, 1.0, c.top + c.height]));
        let (x, end) = (me.view.to_screen(c.page, b.x, 0.0).0, me.view.to_screen(c.page, b.x + b.w, 0.0).0);
        Some((x, r.1, end - x, r.3))
    });
    let tools: &[&str] = if !me.d.s.sel.is_collapsed() {
        &["look", "ai"]
    } else if heading(me).and_then(|i| me.outline.get(i)).is_some_and(|h| Some(h.0) == me.d.s.sel.focus.path.0.first().map(|b| *b as usize)) {
        &["outl", "look"]
    } else {
        &["look", "ins", "ai"]
    };
    let id = me.sh.id;
    let Some(f) = &mut me.face else { return };
    match place {
        Some(r) => f.loom.touched(r, tools),
        None => f.loom.untouched(),
    }
    for r in f.loom.dirty() {
        cx.mark_area(id, r);
    }
}

/// The document or the caret changed: the points and the widgets that show it follow.
pub fn sync(me: &mut Word, cx: &mut Cx<Word>) {
    if me.sh.home {
        return;
    }
    let new = knots(me);
    waits(me);
    let now = seen(me);
    let id = me.sh.id;
    let Some(f) = &mut me.face else { return };
    if new {
        cx.mark_area(id, f.loom.thread_area());
    }
    let was = std::mem::replace(&mut f.seen, now);
    let mut mark = |tile: &str| {
        if let Some(r) = f.loom.area(tile) {
            cx.mark_area(id, r);
        }
    };
    if (was.dirty, was.words, was.heading) != (now.dirty, now.words, now.heading) {
        mark("outl");
    }
    if was.chosen != now.chosen {
        mark("ins");
        mark("ai");
    }
    if was.threads != now.threads {
        mark("ai");
    }
    if was.waits != now.waits {
        mark("page");
    }
}

/// The first line of a document just opened stands near the top: the paper over it is
/// further up.
pub fn begin(me: &mut Word) {
    waits(me);
    let Some(p) = me.lay.pages.first().filter(|p| me.board && p.header.is_empty()) else { return };
    me.view.jump(0.0, p.body.y * me.view.zoom() + me.view.pad - FIRST);
}

/// A widget to paint again.
pub fn mark(me: &Word, cx: &mut Cx<Word>, tile: &str) {
    if let Some(r) = me.face.as_ref().and_then(|f| f.loom.area(tile)) {
        cx.mark_area(me.sh.id, r);
    }
}

/// Where what a touch opens hangs from.
pub fn anchor(me: &Word) -> Option<R> {
    me.face.as_ref().map(|f| (f.touched.0 - 1.0, f.touched.1 - 1.0, 2.0, 2.0))
}

/// The panels of the window are widgets that grow here.
pub fn toggle(me: &mut Word, cx: &mut Cx<Word>, p: Pane) -> bool {
    let Some(f) = &mut me.face else { return false };
    let id = if p == Pane::Comments { "ai" } else { "outl" };
    let to = if f.loom.grown() == Some(id) { None } else { Some(id) };
    f.loom.grow(to);
    me.relayout(cx);
    true
}

// ---------- Hands ----------

/// Over the paper, a panel or the find bar: the pointer is the document's.
fn on_live(me: &Word, x: f32, y: f32) -> bool {
    if me.drag.is_some() || me.rule_drag.is_some() {
        return true;
    }
    if me.face.as_ref().is_some_and(|f| f.loom.covers(x, y)) {
        return false;
    }
    let body = |r: R| (r.0, r.1 + view::PANE_HEAD, r.2, r.3 - view::PANE_HEAD);
    let page = me.face.as_ref().and_then(|f| f.loom.area("page"));
    !me.sh.home && (page.is_some_and(|r| inside(r, x, y)) || [me.lay_outline, me.lay_comments].into_iter().any(|r| r.2 > 0.0 && inside(body(r), x, y)))
}

/// The pointer on the board; false: it is the document's.
pub fn pointer(me: &mut Word, cx: &mut Cx<Word>, ev: Pointer) -> bool {
    if me.face.is_none() || me.sh.popup.is_some() {
        return false;
    }
    let (x, y) = match ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } | Pointer::Release { x, y, .. } => (x, y),
        Pointer::Scroll { .. } => me.sh.pointer,
        Pointer::Leave => (-1.0, -1.0),
    };
    me.sh.pointer = (x, y);
    let id = me.sh.id;
    if let Some(f) = &mut me.face {
        if !matches!(ev, Pointer::Press { .. }) {
            f.loom.see(&ev);
        }
        for r in f.loom.dirty() {
            cx.mark_area(id, r);
        }
    }
    let live = on_live(me, x, y);
    if me.sh.home && !me.face.as_ref().is_some_and(|f| f.loom.covers(x, y)) && on_shelf(me, cx, ev, x, y) {
        return true;
    }
    let Some(f) = &mut me.face else { return false };
    if matches!(ev, Pointer::Press { .. }) {
        f.touched = (x, y);
    }
    if live && !f.loom.holding() {
        return false;
    }
    let grown = f.loom.grown();
    let out = f.loom.pointer(&ev);
    if grown != f.loom.grown() {
        me.relayout(cx);
    }
    if me.hover.is_some() {
        input::pointer(me, cx, Pointer::Leave);
    }
    if let Some(o) = out {
        done(me, cx, o);
    }
    if let Some(f) = &mut me.face {
        for r in f.loom.dirty() {
            cx.mark_area(id, r);
        }
    }
    true
}

/// The recent documents on their widget.
fn on_shelf(me: &mut Word, cx: &mut Cx<Word>, ev: Pointer, x: f32, y: f32) -> bool {
    let id = me.sh.id;
    let Some(f) = &mut me.face else { return false };
    let Some(r) = f.loom.area("shelf").filter(|_| !f.loom.holding()) else { return false };
    let over = inside(r, x, y);
    let hit = me.sh.start.hit(x - r.0, y - r.1 + f.cut).filter(|_| over);
    if hit != f.over {
        f.over = hit;
        cx.mark_area(id, r);
    }
    if !over {
        return false;
    }
    match ev {
        Pointer::Scroll { dy } if me.sh.start.scroll.by(dy) => cx.mark_area(id, r),
        Pointer::Press { button: BTN_LEFT, .. } => {
            let e = match hit {
                Some(start::Hit::Open) => Ev::Do(Act::Open),
                Some(start::Hit::File(i)) => me.sh.start.docs.get(i as usize).map_or(Ev::Done, |d| Ev::Open(d.path.clone())),
                None => Ev::Done,
            };
            input::event(me, cx, e);
        }
        _ => {}
    }
    true
}

/// A key on the board; false: it is the document's.
pub fn key(me: &mut Word, cx: &mut Cx<Word>, k: &Key) -> bool {
    if me.face.is_none() || me.sh.popup.is_some() {
        return false;
    }
    let field = me.find.what.focused || me.find.with.focused;
    let id = me.sh.id;
    let Some(f) = &mut me.face else { return false };
    let along = matches!(k.code, code::LEFT | code::RIGHT);
    let mine = if f.loom.takes(k) {
        true
    } else if me.sh.home {
        // Ctrl with a letter is a command, Esc goes back to the document.
        !k.ctrl && k.code != code::ESC
    } else if field {
        false
    } else if along && k.alt && !k.ctrl {
        true
    } else if me.preview.is_some() {
        along || (k.code != code::ESC && !k.ctrl && !k.alt && k.text().is_some_and(|c| !c.is_whitespace()))
    } else {
        // The page is written on: what has grown goes back first.
        k.code == code::ESC && (f.loom.grown().is_some() || f.loom.has_tools()) && !me.find.open && !me.in_head
    };
    if !mine {
        return false;
    }
    let grown = f.loom.grown();
    let Ok(out) = f.loom.key(k) else { return false };
    if grown != f.loom.grown() {
        me.relayout(cx);
    }
    if let Some(o) = out {
        done(me, cx, o);
    }
    if let Some(f) = &mut me.face {
        for r in f.loom.dirty() {
            cx.mark_area(id, r);
        }
    }
    true
}

fn done(me: &mut Word, cx: &mut Cx<Word>, out: Out<Touch>) {
    match out {
        Out::Press(Touch::Size, at) => {
            if let Some(f) = &mut me.face {
                f.slides = Some(me.d.s.undo_mark());
            }
            slide(me, cx, at.0);
        }
        Out::Drag(Touch::Size, at, end) => {
            slide(me, cx, at.0);
            if end {
                if let Some(f) = &mut me.face {
                    f.slides = None;
                }
                cx.mark(me.sh.id);
            }
        }
        Out::Press(h, _) => touch(me, cx, h),
        Out::Drag(..) => {}
        Out::Go(i) => travel(me, cx, i),
        Out::Say(s) => input::ask_chat(&s),
        Out::All => {
            let v = me.window_menu(me.sh.id);
            if let Some(f) = &mut me.face {
                f.loom.everything(&v);
            }
        }
        Out::Run(n) => me.window_menu_run(cx, me.sh.id, n),
        Out::Other(0) => {
            if let Some(f) = &me.face {
                me.sh.lay.title = f.loom.names_area();
            }
            input::documents(me, cx);
        }
        Out::Other(i) => {
            if let Some(r) = other(me).into_iter().nth(i - 1) {
                input::event(me, cx, Ev::Open(r.0));
            }
        }
    }
}

/// To point `i` of the thread.
fn travel(me: &mut Word, cx: &mut Cx<Word>, i: usize) {
    if i == 0 {
        input::event(me, cx, Ev::Home);
        return;
    }
    if me.sh.home {
        input::event(me, cx, Ev::Document);
    }
    let Some(to) = me.face.as_ref().and_then(|f| f.past.ends.get(i - 1).copied().filter(|_| i != f.past.at() + 1)) else { return };
    let now = me.d.s.undo_depth();
    if to < now {
        me.d.run("edit.undoTo", json!({"count": now - to}));
    } else {
        for _ in now..to {
            me.d.run("edit.redo", json!({}));
        }
    }
    // A step on the whole text comes back with all of it selected: only the place is wanted.
    me.d.s.sel.focus = me.d.s.sel.anchor.clone();
    me.after(cx, true);
}

/// Runs `f` on the selection, or on what `all` selects when there is none.
fn on_text(me: &mut Word, all: &str, id: &str, p: serde_json::Value) {
    if !me.d.s.sel.is_collapsed() {
        me.d.run(id, p);
        return;
    }
    let was = me.d.s.sel.clone();
    me.d.run(all, json!({}));
    me.d.run(id, p);
    me.d.s.sel = was;
}

fn slide(me: &mut Word, cx: &mut Cx<Word>, part: f32) {
    let n = size_at(part);
    if me.preview.is_some() || me.look.size.parse::<f32>() == Ok(n) {
        return;
    }
    on_text(me, "select.paragraph", "format.size", json!({"size": n}));
    // A slide is one step, however many sizes it went through.
    if let Some(m) = me.face.as_ref().and_then(|f| f.slides) {
        me.d.s.merge_undo_since(m);
    }
    me.after(cx, false);
}

fn touch(me: &mut Word, cx: &mut Cx<Word>, h: Touch) {
    match h {
        Touch::Do(a) => input::act(me, cx, a),
        Touch::Item(what, id) => input::menu(me, cx, what, id),
        Touch::Heading(i) => input::go_heading(me, cx, i),
        Touch::Face(i) => {
            on_text(me, "select.all", "format.font", json!({"name": FACES[i % FACES.len()]}));
            me.after(cx, false);
        }
        Touch::Size => {}
        Touch::Zoom => input::zoom_menu(me, cx),
        Touch::Today => drop(me.run(cx, "text.insert", json!({"text": lite_office::files::local_time(lite_office::files::now(), "%-d %B %Y")}))),
        Touch::Head(top) => {
            me.head_page = me.view.current();
            input::menu(me, cx, tag::CONTEXT, if top { 10 } else { 11 });
        }
        Touch::Propose => input::ask_about(me, cx, t("lite.word.proposePrompt"), ""),
        Touch::Pick(id) => {
            if let Some(f) = &mut me.face {
                match f.picked.iter().position(|p| *p == id) {
                    Some(i) => drop(f.picked.remove(i)),
                    None => f.picked.push(id),
                }
            }
            input::show_comment(me, cx, id);
        }
        Touch::Fill | Touch::Mine => {
            let Some((at, name)) = me.face.as_ref().and_then(|f| f.end.clone()) else { return };
            if let Some(f) = &mut me.face {
                f.mine.push(name.clone());
                f.end = None;
            }
            if h == Touch::Fill {
                input::ask_about(me, cx, &i18n::tf("lite.word.fillPrompt", &[("name", &name)]), "");
            } else {
                write_under(me, cx, at);
            }
        }
        Touch::Apply => {
            let all: Vec<u32> = proposals(me).iter().map(|p| p.0).collect();
            let some: Vec<u32> = all.iter().copied().filter(|id| me.face.as_ref().is_some_and(|f| f.picked.contains(id))).collect();
            let ids: Vec<String> = if some.is_empty() { all } else { some }.iter().map(u32::to_string).collect();
            input::ask_about(me, cx, &i18n::tf("lite.word.applyPrompt", &[("ids", &ids.join(", "))]), "");
        }
    }
    // The widgets show what is on now.
    cx.mark(me.sh.id);
}

/// The caret goes to the line under the heading at `at`, a new one when there is none.
fn write_under(me: &mut Word, cx: &mut Cx<Word>, at: usize) {
    let last = at + 1 >= me.d.s.doc.body.len();
    let end = me.d.s.doc.body.get(at).and_then(|b| b.as_para()).map_or(0, |p| p.plain_text().len());
    let pos = if last { wordcraft_doc::Pos::body(at, end) } else { wordcraft_doc::Pos::body(at + 1, 0) };
    me.run_quiet(cx, "caret.set", json!({"pos": pos}));
    if last {
        me.run(cx, "text.newParagraph", json!({}));
    }
    me.after(cx, true);
}

/// The board moves on.
pub fn tick(me: &mut Word, cx: &mut Cx<Word>) {
    let id = me.sh.id;
    let Some(f) = &mut me.face else { return };
    let dt = f.last.elapsed().as_secs_f32();
    f.last = Instant::now();
    if f.loom.tick(dt) {
        for r in f.loom.dirty() {
            cx.mark_area(id, r);
        }
    }
}

// ---------- Painting ----------

pub fn paint(me: &mut Word, cv: &mut Canvas) {
    let Some(mut f) = me.face.take() else { return };
    let home = me.sh.home;
    let title = if home { t(me.sh.kind.title).to_string() } else { me.title() };
    let say = if home { String::new() } else { said(me) };
    let (shelf, page) = (f.loom.area("shelf").unwrap_or_default(), f.loom.area("page").unwrap_or_default());
    f.room = if home { R::default() } else { under(me, f.end.as_ref()).unwrap_or_default() };
    let (room, name) = (f.room, f.end.as_ref().map_or("", |e| &e.1));
    f.loom.fogs(if room.3 <= 0.0 {
        Vec::new()
    } else {
        let ways = vec![(i18n::tf("lite.fog.writes", &[("name", &f.who)]), Touch::Fill), (t("lite.fog.mine").to_string(), Touch::Mine)];
        vec![Fog { id: END, at: vec![room], ground: Color::WHITE, hue: BLUE, say: i18n::tf("lite.fog.unwritten", &[("name", name)]), ways, inside: false }]
    });
    let (picked, over, cut, text) = (&f.picked, f.over, f.cut, &mut f.text);
    f.loom.paint(cv, text, &title, &say, |id, p| match id {
        "page" => paint_page(me, p, page, room),
        "outl" => paint_outline(me, p),
        "look" => paint_look(me, p),
        "ins" => paint_insert(me, p),
        "ai" => paint_ai(me, p, picked),
        "shelf" => paint_shelf(me, p, shelf, cut, over),
        "new" => paint_new(p),
        _ => paint_open(p),
    });
    me.face = Some(f);
    me.sh.paint_over(cv, &[], &[]);
}

/// What is told over the thread: the page, the words, whether it is saved.
fn said(me: &Word) -> String {
    if me.sh.busy.is_some() {
        return format!("{}\u{2026}", me.title());
    }
    match (me.d.dirty(), me.saved_at) {
        (true, _) => format!("{} \u{b7} {}", me.status.0, t("plugin.word.state.unsaved")),
        (false, Some(at)) => format!("{} \u{b7} {}", me.status.0, i18n::tf("plugin.word.state.saved", &[("time", &lite_office::files::local_time(at, "%H:%M"))])),
        _ => me.status.0.clone(),
    }
}

/// Where the text under the heading that waits would be.
fn under(me: &Word, end: Option<&(usize, String)>) -> Option<R> {
    let c = me.lay.caret_on(&wordcraft_doc::Pos::body(end?.0, 0), 0)?;
    let b = me.lay.pages.get(c.page)?.body;
    let r = me.view.rect_to_screen(c.page, [b.x, c.top + c.height * 1.5, b.x + b.w, c.top + c.height * 1.5 + LINE * LINES as f32]);
    // Only where all of it shows.
    let v = me.lay_page;
    (r.1 >= v.1 && r.1 + r.3 <= v.1 + v.3).then_some(r)
}

fn paint_page(me: &mut Word, p: &mut Pen<Touch>, r: R, room: R) {
    p.window(|cv, _| {
        // Whole pixels only: part of one is seen as a line outside the corners.
        let (x, y) = (r.0.ceil(), r.1.ceil());
        fill_rect(cv, x, y, (r.0 + r.2).floor() - x, (r.1 + r.3).floor() - y, Color::WHITE);
        view::paint_paper(me, cv);
        // Lines without words: something could be written here.
        let row = room.3 / LINES as f32;
        for i in 0..LINES {
            let w = room.2 * [0.98, 0.92, 0.96, 0.55][i % 4];
            fill_rrect(cv, room.0, room.1 + row * (i as f32 + 0.3), w, row * 0.4, row * 0.2, lite_ui::color::fade(lite_ui::loom::hex(BLUE), 0.45));
        }
    });
}

fn paint_shelf(me: &mut Word, p: &mut Pen<Touch>, r: R, cut: f32, over: Option<start::Hit>) {
    p.window(|cv, text| {
        clipped(cv, r, |cv| {
            cv.shifted(r.0, r.1 - cut, |cv| me.sh.start.paint(cv, text, &me.sh.kind, |h| if over == Some(h) { 1.0 } else { 0.0 }));
        });
    });
}

/// A line to touch, with an icon before it.
fn line(p: &mut Pen<Touch>, mark: &str, s: &str, h: Touch) {
    let (x, y, w) = (p.pad, p.y, p.inner());
    icon::draw(p.cv, mark, x + 9.0, y + 16.0, 18.0, p.skin.ink);
    p.text.draw_fit(p.cv, s, x + 28.0, baseline(y, 32.0, 16.0), 16.0, Weight::Regular, p.skin.ink, w - 28.0);
    p.hit((x - 6.0, y, w + 12.0, 32.0), s, false, h);
    p.y += 32.0;
}

/// As many of the small words as there are rows for over `low`.
fn chips(p: &mut Pen<Touch>, v: &[(&str, bool, Touch)], low: f32, at_foot: bool) {
    let room = ((p.h - p.pad - low - p.y + 7.0) / CHIPS).floor().max(1.0) as usize;
    let mut n = v.len();
    while n > 1 && rows(p.text, &v[..n], p.inner()) > room {
        n -= 1;
    }
    p.chips(&v[..n], at_foot);
}

fn paint_new(p: &mut Pen<Touch>) {
    p.title(t("plugin.word.toolbar.newDocument"), "");
    let all: Vec<_> = input::templates().enumerate().map(|(i, (mark, name))| (mark, name, Touch::Item(tag::NEW, i as u32))).collect();
    if p.h - p.pad - p.y >= all.len() as f32 * 32.0 {
        for (mark, name, h) in all {
            line(p, mark, name, h);
        }
    } else {
        let v: Vec<_> = all.into_iter().map(|(_, name, h)| (name, false, h)).collect();
        chips(p, &v, 0.0, true);
    }
}

fn paint_open(p: &mut Pen<Touch>) {
    p.title(t("lite.office.open"), "");
    p.words(".odt  .docx  .rtf  .md  .html  .txt", 16.0, p.pad + 50.0);
    p.round(Mark::Icon("ui/folder-open"), t("lite.office.open"), Touch::Do(Act::Open));
}

fn paint_outline(me: &mut Word, p: &mut Pen<Touch>) {
    let words = i18n::tp("plugin.word.hero.words", me.words as i64, &[]);
    p.title(t("plugin.word.toolbar.outline"), &words);
    if p.big {
        p.window(|cv, _| view::paint_outline(me, cv));
        let v = paper_chips(me);
        p.chips(&v, true);
        return;
    }
    let dirty = me.d.dirty();
    let free = if dirty { 46.0 } else { 0.0 };
    if me.outline.is_empty() {
        p.words(t("plugin.word.nav.empty"), 16.0, p.pad + free);
    }
    // The heading the caret is under is always among those that show.
    let (tall, now) = (27.0, heading(me));
    let room = ((p.h - p.pad * 0.6 - p.y) / tall).max(1.0) as usize;
    let first = now.map_or(0, |n| (n + 1).saturating_sub(room));
    for (i, (_, level, s)) in me.outline.iter().enumerate().skip(first).take(room) {
        let x = p.pad + f32::from(level - 1) * 14.0;
        let on = now == Some(i);
        let (weight, ink) = (if on { Weight::Medium } else { Weight::Regular }, if on || *level == 1 { p.skin.ink } else { p.skin.muted });
        let low = p.y + tall > p.h - p.pad - 40.0;
        let end = p.w - p.pad - if low { free } else { 0.0 };
        p.text.draw_fit(p.cv, s, x, baseline(p.y, tall, 16.0), 16.0, weight, ink, end - x);
        p.hit((x - 6.0, p.y, end - x + 6.0, tall), s, on, Touch::Heading(i));
        p.y += tall;
    }
    if dirty {
        let r = 19.0;
        p.round_at((p.w - p.pad - r, p.h - p.pad - r), r, Mark::Icon("ui/save"), t("lite.office.save"), Touch::Do(Act::Save));
    }
}

/// "Aa" in three faces, for the selection or for all the text.
fn paint_faces(me: &mut Word, p: &mut Pen<Touch>) {
    let mut x = p.pad;
    for (i, name) in FACES.iter().enumerate() {
        let on = me.look.font == *name;
        let r = (x, p.y, 50.0, 32.0);
        fill_rrect(p.cv, r.0, r.1, r.2, r.3, 16.0, if on { p.skin.accent } else { p.skin.line });
        me.painter.sample(p.cv, name, (r.0 + r.2 / 2.0, r.1 + 21.5), 16.0, if on { p.skin.on } else { p.skin.ink });
        p.hit(r, name, on, Touch::Face(i));
        x += 57.0;
    }
    p.y += CHIPS;
}

fn paint_size(me: &Word, p: &mut Pen<Touch>) {
    let n = me.look.size.replace(',', ".").parse::<f32>().unwrap_or(0.0);
    let value = if n > 0.0 { format!("{} pt", me.look.size) } else { String::new() };
    p.slider(t("plugin.word.toolbar.size"), &value, part_of(n.max(SIZES.0)), Touch::Size);
}

/// Round marks in rows, those that are on filled.
fn rounds(p: &mut Pen<Touch>, v: &[(&'static str, &str, bool, Act)]) {
    let r = 17.0;
    let mut x = p.pad + r;
    for (mark, name, on, a) in v {
        if x + r > p.w - p.pad {
            x = p.pad + r;
            p.y += 2.0 * r + 7.0;
        }
        let own = p.skin;
        if !on {
            (p.skin.accent, p.skin.on) = (p.skin.line, p.skin.ink);
        }
        p.round_at((x, p.y + r), r, Mark::Icon(mark), name, Touch::Do(*a));
        p.skin = own;
        x += 2.0 * r + 7.0;
    }
    p.y += 2.0 * r + 9.0;
}

fn paint_look(me: &mut Word, p: &mut Pen<Touch>) {
    p.title(t("lite.word.look"), if p.big { "" } else { &me.look.style });
    if !p.big {
        p.y += 1.0;
        paint_faces(me, p);
        p.y = p.y.max(p.h - p.pad - 40.0);
        return paint_size(me, p);
    }
    let l = me.look.clone();
    let styles = input::styles();
    let mut v: Vec<(&str, bool, Touch)> = styles.iter().enumerate().map(|(i, s)| (*s, l.style == *s, Touch::Item(tag::STYLE, i as u32))).collect();
    v.push((t("lite.office.other"), !styles.contains(&l.style.as_str()), Touch::Do(Act::Style)));
    p.chips(&v, false);
    p.y += 3.0;
    let y = p.y;
    paint_faces(me, p);
    // The face by its name, from the list of all.
    let (x, end) = (p.pad + 175.0, p.y);
    let own = (p.pad, p.w);
    (p.pad, p.w, p.y) = (x, p.w - own.0 + x, y);
    let face = if l.font.is_empty() { t("plugin.word.toolbar.font") } else { &l.font };
    p.chips(&[(face, !FACES.contains(&l.font.as_str()), Touch::Do(Act::Font))], false);
    (p.pad, p.w, p.y) = (own.0, own.1, end);
    paint_size(me, p);
    p.y += 4.0;
    let k = |s: &str| i18n::tn("plugin.word.toolbar", s);
    rounds(p, &[
        ("ui/bold", k("bold"), l.on[0], Act::Bold),
        ("ui/italic", k("italic"), l.on[1], Act::Italic),
        ("ui/underline", k("underline"), l.on[2], Act::Underline),
        ("ui/strikethrough", k("strike"), l.on[3], Act::Strike),
        ("ui/text-color", k("color"), l.ink.is_some_and(|c| c != [0, 0, 0]), Act::Ink),
        ("ui/highlight", k("highlight"), l.highlight.is_some(), Act::Highlight),
        ("ui/clear-format", k("clear"), false, Act::Clear),
        ("ui/type", k("sizeAuto"), false, Act::Size),
        ("ui/align-left", k("alignLeft"), l.align == 0, Act::Left),
        ("ui/align-center", k("alignCenter"), l.align == 1, Act::Center),
        ("ui/align-right", k("alignRight"), l.align == 2, Act::Right),
        ("ui/align-justify", k("justify"), l.align == 3, Act::Justify),
        ("ui/list", k("bulletList"), l.bullets, Act::Bullets),
        ("ui/list-ordered", k("numberedList"), l.numbers, Act::Numbers),
        ("ui/outdent", k("outdent"), false, Act::Outdent),
        ("ui/indent", k("indent"), false, Act::Indent),
    ]);
    p.y += 6.0;
    p.title(t("plugin.word.design.title"), "");
    let d = me.d.design();
    let of = |s: &str| i18n::tn("plugin.word.design", s);
    let theme = |id: u32, name: &str| (i18n::tn("plugin.word.design.template", name), d.template == name || (name == "plain" && d.template.is_empty()), Touch::Item(tag::DESIGN, id));
    p.chips(&[theme(1, "plain"), theme(2, "classic"), theme(3, "modern"), theme(4, "minimal")], false);
    let all = [
        (of("cover"), d.cover, Touch::Item(tag::DESIGN, 10)),
        (of("toc"), d.toc, Touch::Item(tag::DESIGN, 11)),
        (of("header"), d.header, Touch::Item(tag::DESIGN, 12)),
        (of("pageNumbers"), d.page_numbers, Touch::Item(tag::DESIGN, 13)),
        // Paper, margins, accent, the author: the rest of the design's own menu.
        (t("lite.office.other"), false, Touch::Do(Act::Design)),
    ];
    chips(p, &all, 0.0, false);
}

fn paint_insert(me: &mut Word, p: &mut Pen<Touch>) {
    p.title(t("lite.word.insert"), "");
    let mut v = insert_chips(me);
    if !p.big {
        return chips(p, &v, 0.0, true);
    }
    v.extend(more_chips(me));
    p.chips(&v, false);
    if me.look.table {
        p.y += 6.0;
        p.title(t("lite.word.table"), "");
        let k = |s: &str| i18n::tn("plugin.word.table", s);
        let v = [(k("addRow"), false, Touch::Do(Act::RowAdd)), (k("deleteRow"), false, Touch::Do(Act::RowDel)), (k("addColumn"), false, Touch::Do(Act::ColAdd)), (k("deleteColumn"), false, Touch::Do(Act::ColDel))];
        chips(p, &v, 0.0, false);
    }
}

fn paint_ai(me: &mut Word, p: &mut Pen<Touch>, picked: &[u32]) {
    if p.big {
        p.title(t("lite.word.assistant"), "");
        p.chips(&ask_chips(me), false);
        p.y += 6.0;
        p.title(t("plugin.word.comments.title"), &me.threads.len().to_string());
        p.window(|cv, _| view::paint_comments(me, cv));
        return;
    }
    let list = proposals(me);
    if list.is_empty() {
        p.title(t("lite.word.assistant"), "");
        let foot = p.h - p.pad - 40.0;
        for (i, (name, needs)) in input::asks().enumerate() {
            if !needs && p.y + 32.0 <= foot {
                line(p, input::ask_mark(i), name, Touch::Item(tag::AI, i as u32));
            }
        }
        p.button(t("lite.word.proposals"), false, Touch::Propose);
        return;
    }
    let chosen = list.iter().filter(|l| picked.contains(&l.0)).count();
    p.title(t("lite.word.proposals"), &format!("{chosen} / {}", list.len()));
    let room = ((p.h - p.pad - 38.0 - p.y) / 32.0).max(1.0) as usize;
    for (id, s) in list.iter().take(room) {
        p.choice(s.lines().next().unwrap_or(""), "", picked.contains(id), Touch::Pick(*id));
    }
    p.button(t("lite.word.apply"), false, Touch::Apply);
}

/// The scale the paper may be read at: as large as the board is.
pub fn full(me: &Word) -> f32 {
    let k = if me.board { (me.sh.w / 1140.0).min(me.sh.h / 790.0).max(1.0) } else { 1.0 };
    FULL * k
}

/// Whether the rulers show from the start: on a board only once they were asked for.
pub fn ruler_flag(board: bool) -> (&'static str, bool) {
    if board { ("ruler.board", false) } else { ("ruler", true) }
}

pub fn ruler_on(board: bool) -> bool {
    let (key, on) = ruler_flag(board);
    STORE.flag(key, on)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wordcraft_doc::Document;

    fn session() -> Session {
        Session::new(Document::new())
    }

    #[test]
    fn the_history_is_points_and_goes_both_ways() {
        let mut s = session();
        let mut p = Past::default();
        let run = |s: &mut Session, id: &str, v: serde_json::Value| drop(s.run(id, &v).unwrap());
        p.read(&s);
        assert_eq!((p.points.len(), p.at()), (0, 0));
        run(&mut s, "text.insert", json!({"text": "One"}));
        run(&mut s, "text.newParagraph", json!({}));
        run(&mut s, "text.insert", json!({"text": "Two"}));
        run(&mut s, "para.heading1", json!({}));
        assert!(p.read(&s));
        assert!(!p.read(&s));
        assert_eq!(p.points.iter().map(|p| p.0).collect::<Vec<_>>(), ["lite.word.text", "plugin.word.toolbar.style"]);
        assert_eq!((p.at(), p.ends.clone()), (2, vec![0, 3, 4]));
        // Back: the points ahead keep their names.
        run(&mut s, "edit.undoTo", json!({"count": 4}));
        p.read(&s);
        assert_eq!((p.points.len(), p.at()), (2, 0));
        run(&mut s, "edit.redo", json!({}));
        p.read(&s);
        assert_eq!((p.points.len(), p.at()), (2, 1));
        // Something else from here: what was ahead is gone.
        run(&mut s, "insert.table", json!({"rows": 2, "cols": 2}));
        p.read(&s);
        assert_eq!(p.points.last().map(|p| p.0), Some("lite.word.table"));
        assert_eq!((p.points.len(), p.at()), (2, 2));
    }

    #[test]
    fn the_size_slides_over_the_sizes_of_a_text() {
        assert_eq!((size_at(0.0), size_at(1.0)), (8.0, 72.0));
        for n in [8.0, 11.0, 12.0, 24.0, 48.0, 72.0] {
            assert_eq!(size_at(part_of(n)), n);
        }
    }

    #[test]
    fn every_point_has_a_name_in_every_language() {
        let all = ["Typing", crate::doc::FOLLOWED, "Bold", "Font", "Apply Style", "Bullets", "Design", "Table", "Pictures", "Link", "Page Number", "Header", "New Comment", "Cut", "Paste", "Replace", "Sort"];
        let own: serde_json::Value = serde_json::from_str(include_str!("../i18n/en.json")).unwrap();
        for s in all {
            let k = called(s).0;
            assert!(own.get(k).is_some() || k.starts_with("lite.office."), "{k}");
        }
    }
}
