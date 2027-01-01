//! Mail's other face, in the experimental session (docs/boards.md): the same window, state
//! and actions as widgets over a thread ([`lite_ui::loom`]). The message has the window,
//! with the list beside it and the reply under it; who writes, what is attached and what
//! follows come beside what is touched in it. The folders, the messages opened and what was
//! written are the points of the thread: going back to one opens it again.
//!
//! The list, the message, the folders and the compose are the window's own, placed on
//! their widgets. A reply that was prepared and not sent, by the assistant or by hand, is a
//! draft like any other: it waits in fog under its message, to be sent or gone on with.

use std::time::Instant;

use lite_mail_core::cache::{self, Filter};
use lite_mail_core::compose::Mode;
use lite_mail_core::{drafts, markup};
use lite_ui::app::{App as _, Cx, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::canvas::fill_rrect;
use lite_ui::feedback;
use lite_ui::keys::code;
use lite_ui::loom::{Fog, Grow, Knot, Look, Loom, Mark, Out, Pen, Place, Tile, AMBER, BLUE, GREEN, PINK, TEAL, VIOLET};
use lite_ui::text::baseline;
use lite_ui::{i18n, icon, inside, theme, Canvas, Key, Text, Weight, R};

use crate::compose::{Field, Prefill};
use crate::model::{self, Row};
use crate::{cm, t, Act, CtxFor, Focus, Hit, Lay, Mail, USER};

/// The session that has this face says so.
const ASKED: &str = "LITE_LOOM";
/// A widget's name over what it holds, and the height of a row of small words.
const HEAD: f32 = 44.0;
const CHIPS: f32 = 39.0;
const LINE: f32 = 32.0;
/// What scrolls stays this far from the edges: its pixels never reach the round corners.
const EDGE: f32 = 9.0;
/// Points kept, and messages of one sender that are looked up.
const MOST: usize = 40;
const LATEST: usize = 100;
/// Under this width the reply has no controls in its place: it grows to be written.
const TIGHT: f32 = 300.0;

const SIDE: Place = [3.0, 0.0, 2.0, 4.0];
const WIDE: Place = [0.0, 0.0, 3.0, 4.0];
const LIST: Place = [0.0, 0.0, 1.2, 4.0];
const BESIDE: Grow = Grow::Places(&[("who", SIDE), ("msg", WIDE)]);

/// A folder, and what begins from it.
const INBOX: [Tile; 4] = [
    Tile::main("list", [0.0, 0.0, 4.0, 4.0], BLUE),
    Tile::tool("new", [4.0, 0.0, 1.0, 1.0], AMBER).filled().stays(),
    Tile::tool("where", [4.0, 1.2, 1.0, 1.5], GREEN).grows(Grow::Places(&[("where", SIDE), ("list", WIDE)])),
    Tile::tool("show", [4.0, 2.7, 1.0, 1.3], VIOLET).grows(Grow::Places(&[("show", [3.0, 0.0, 2.0, 2.0]), ("list", WIDE), ("where", [3.0, 2.0, 1.0, 2.0]), ("new", [4.0, 2.0, 1.0, 2.0])])),
];

const MSG: Tile = Tile::main("msg", [1.2, 0.0, 3.8, 3.0], BLUE).grows(Grow::Beside(&["who", "att", "then"]));
const ALONE: Tile = Tile::main("msg", [1.2, 0.0, 3.8, 3.0], BLUE).grows(Grow::Beside(&["who", "then"]));
const REPLY: Tile = Tile::main("re", [1.2, 3.0, 3.8, 1.0], PINK).grows(Grow::Places(&[("re", [2.4, 0.0, 2.6, 4.0]), ("msg", [0.0, 0.0, 2.4, 4.0])]));
const FILES: Tile = Tile::tool("att", [4.0, 1.0, 1.2, 1.0], GREEN).grows(Grow::Places(&[("att", SIDE), ("msg", WIDE)]));

/// A message with files, and one without.
const READ: [Tile; 6] = [
    Tile::main("list", LIST, BLUE),
    MSG,
    Tile::tool("who", [4.0, 0.0, 1.2, 1.0], PINK).filled().calm().grows(BESIDE),
    FILES,
    Tile::tool("then", [4.0, 2.0, 1.2, 1.2], AMBER).filled().calm().grows(Grow::Places(&[("then", SIDE), ("msg", WIDE)])),
    REPLY,
];
const PLAIN: [Tile; 5] = [
    Tile::main("list", LIST, BLUE),
    ALONE,
    Tile::tool("who", [4.0, 0.0, 1.2, 1.0], PINK).filled().calm().grows(BESIDE),
    Tile::tool("then", [4.0, 1.4, 1.2, 1.2], AMBER).filled().calm().grows(Grow::Places(&[("then", SIDE), ("msg", WIDE)])),
    REPLY,
];
/// The room for a list beside a message, on a phone: none.
const NONE: Place = [0.0, 0.0, 0.0, 0.0];
/// A message that answers none.
const WRITE: [Tile; 2] = [Tile::main("list", LIST, BLUE), Tile::main("re", [1.2, 0.0, 3.8, 4.0], PINK)];
/// No account yet.
const SETUP: [Tile; 1] = [Tile::main("setup", [0.0, 0.0, 5.0, 4.0], AMBER)];

/// What can be touched on a widget.
#[derive(Clone, Debug, PartialEq)]
pub enum Touch {
    Do(Act),
    /// A command of the message's menu.
    Item(u32),
    /// Row `n` of the folders.
    Folder(usize),
    /// Back to the list.
    Back,
    Answer(Mode),
    /// The assistant prepares a reply, or puts what is fixed in the calendar.
    Propose,
    Calendar,
    /// Attachment `n`: open it, or save it.
    File(usize, bool),
    /// To the sender of the message; everything they wrote; their pictures.
    WriteTo,
    Find,
    Trust,
    /// Another message, by folder and id.
    Open(String, String),
    /// The reply that waits is sent as it is, or gone on with.
    Send,
    Mine,
}

/// A point of the thread.
#[derive(Clone, Debug, PartialEq)]
enum Point {
    Folder(String),
    Letter(String, String),
    /// Something written: the compose's number, the draft it became, the message it answers.
    Written { gen: u64, draft: Option<String>, to: Option<(String, String)> },
    Sent(u64),
}

impl Point {
    fn same(&self, other: &Point) -> bool {
        match (self, other) {
            (Point::Written { gen: a, .. }, Point::Written { gen: b, .. }) => a == b,
            _ => self == other,
        }
    }
}

/// Where one has been.
#[derive(Default)]
struct Trail {
    v: Vec<(Point, Knot)>,
    at: usize,
}

impl Trail {
    /// Now `p` shows: a point that is there is gone to, a new one follows this one.
    fn go(&mut self, p: Point, name: String, hue: u32) {
        if let Some(i) = self.v.iter().rposition(|(q, _)| q.same(&p)) {
            self.at = i;
            // A subject may come after its message.
            self.v[i].1.name = name;
            return;
        }
        self.v.truncate(self.at + 1);
        self.v.push((p, Knot { name, hue }));
        if self.v.len() > MOST {
            self.v.remove(0);
        }
        self.at = self.v.len() - 1;
    }

    fn drop(&mut self, gone: impl Fn(&Point) -> bool) {
        while let Some(i) = self.v.iter().position(|(p, _)| gone(p)) {
            self.v.remove(i);
            if self.at >= i {
                self.at = self.at.saturating_sub(1);
            }
        }
    }
}

pub struct Face {
    pub loom: Loom<Touch>,
    text: Text,
    last: Instant,
    trail: Trail,
    /// Where the last touch was: what it opens hangs from there.
    touched: (f32, f32),
    /// The sender of the open message, and their latest messages.
    sender: (String, Vec<Row>),
    /// Drafts that were put away: they do not open by themselves again.
    shown: Vec<String>,
    /// Where the button went down in the message.
    down: Option<(f32, f32)>,
    /// The folders one can go to, as the thread names them.
    others: Vec<String>,
}

impl Face {
    pub fn wanted() -> Option<Face> {
        std::env::var_os(ASKED).filter(|v| v == "1")?;
        let look = Look::load();
        look.dress(BLUE);
        Some(Face { loom: Loom::new(look).with_all(), text: Text::new(), last: Instant::now(), trail: Trail::default(), touched: (0.0, 0.0), sender: Default::default(), shown: Vec::new(), down: None, others: Vec::new() })
    }

    /// The scale of a widget's inside.
    fn unit(&self, id: &str) -> f32 {
        match (self.loom.area(id), self.loom.body(id, 0.0)) {
            (Some(a), Some(b)) => (b.0 - a.0) / 18.0,
            _ => 1.0,
        }
    }
}

type Chips = Vec<(String, bool, Touch)>;

fn chip(s: &str, h: Touch) -> (String, bool, Touch) {
    (s.to_string(), false, h)
}

fn rows(text: &Text, v: &[(String, bool, Touch)], w: f32) -> usize {
    let _own = theme::unscaled();
    let (mut n, mut x) = (1, 0.0);
    for c in v {
        let cw = (text.width(&c.0, 15.0, Weight::Regular) + 26.0).min(w);
        if x > 0.0 && x + cw > w {
            n += 1;
            x = 0.0;
        }
        x += cw + 7.0;
    }
    n
}

/// A name as it begins a line: some of the catalog's words stand inside a sentence.
fn cap(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

fn key_of(me: &Mail) -> Option<(String, String)> {
    me.open.as_ref().map(|o| (o.folder.clone(), o.id.clone()))
}

fn trusted(me: &Mail) -> bool {
    me.open.as_ref().is_some_and(|o| me.prefs.trusted.contains(&o.from_email.to_ascii_lowercase()))
}

// ---------- Places ----------

/// The window's parts stand on the widgets there are now.
pub fn place(me: &mut Mail) {
    let (w, h) = (me.w, me.h);
    follow(me);
    let files = me.open.as_ref().is_some_and(|o| !o.attachments.is_empty());
    let answers = me.compose.is_some();
    let Some(f) = &mut me.face else { return };
    let tiles: &[Tile] = if me.setup.is_some() {
        &SETUP
    } else if me.open.is_some() {
        if files { &READ } else { &PLAIN }
    } else if answers {
        &WRITE
    } else {
        &INBOX
    };
    // On a phone the list has no room beside a message: going back brings it.
    let narrow = w < h && tiles.iter().any(|t| t.id == "list") && tiles.len() != INBOX.len();
    let own: Vec<Tile> = tiles.iter().map(|t| if narrow && t.id == "list" { Tile { at: NONE, ..*t } } else { *t }).collect();
    f.loom.set(&own);
    f.loom.resize(w, h);
    let k = f.unit(if me.setup.is_some() { "setup" } else if me.open.is_some() { "msg" } else if answers { "re" } else { "list" });
    // Inside a widget, under its name, clear of its corners.
    let inner = |id: &str, head: f32| -> R {
        let (Some(r), s) = (f.loom.area(id), f.unit(id)) else { return Default::default() };
        let e = (EDGE * k).ceil();
        let y = (r.1 + head * s).ceil();
        (r.0 + e, y, r.2 - 2.0 * e, (r.1 + r.3 - e - y).max(0.0))
    };
    let mut l = Lay { with_reader: me.open.is_some(), ..Lay::default() };
    l.setup = inner("setup", 8.0);
    l.list = inner("list", HEAD);
    // The search has its place in a folder; beside a message it comes when it is asked for.
    if l.list.2 > 0.0 && (me.open.is_none() && !answers || me.focus == Focus::Search || !me.search.is_empty()) {
        l.search = (l.list.0 + 4.0, l.list.1, l.list.2 - 8.0, 36.0);
        l.list = (l.list.0, l.list.1 + 44.0, l.list.2, (l.list.3 - 44.0).max(0.0));
    }
    // Where not even one row would be whole, the next message alone is there.
    if l.list.3 < crate::list::ROW_H * 1.5 {
        l.list.3 = 0.0;
        if me.focus != Focus::Search {
            l.search = Default::default();
        }
    }
    l.reader = inner("msg", HEAD);
    if l.reader.2 > 0.0 {
        let x = 9.0 * k;
        l.reader = (l.reader.0 + x, l.reader.1, l.reader.2 - 2.0 * x, l.reader.3);
    }
    let folders = f.loom.grown() == Some("where");
    if folders {
        l.rail = inner("where", HEAD);
    }
    let sync = f.loom.area("show").unwrap_or_default();
    let (re, small) = (f.loom.body("re", 38.0).unwrap_or_default(), me.open.is_some() && f.loom.grown() != Some("re"));
    me.top = Default::default();
    me.lay = l;
    me.barred = false;
    me.layout_rail();
    if !folders {
        (me.lay.account, me.lay.folders, me.lay.status) = (Default::default(), Default::default(), sync);
    }
    me.layout_list();
    me.layout_reader();
    me.layout_setup();
    if let Some(c) = &mut me.compose {
        // Too narrow for the words beside Send: they are only shown there.
        c.board = Some((if small && re.2 < TIGHT { Default::default() } else { re }, small));
        c.layout(&me.text, w, h);
    }
}

/// The point that shows now, and who wrote the message on it.
fn follow(me: &mut Mail) {
    let (p, name, hue) = if let Some(c) = &me.compose {
        (Point::Written { gen: c.gen, draft: c.origin.draft_id.clone(), to: c.origin.reply_ref.clone() }, written_name(me), PINK)
    } else if let Some(o) = &me.open {
        let name = if o.subject.trim().is_empty() { t("plugin.mail.list.noSubject").to_string() } else { o.subject.clone() };
        (Point::Letter(o.folder.clone(), o.id.clone()), name, BLUE)
    } else {
        (Point::Folder(me.folder.clone()), model::folder_label(&me.folder), GREEN)
    };
    let from = me.open.as_ref().map(|o| o.from_email.to_ascii_lowercase()).unwrap_or_default();
    let new = me.face.as_ref().is_some_and(|f| f.sender.0 != from);
    let wrote = if new && !from.is_empty() {
        let found = cache::search(&me.db, USER, me.account.as_deref(), None, &format!("from:{from}"), LATEST).unwrap_or_default();
        found.iter().map(Row::from_json).filter(|r| r.from_email.eq_ignore_ascii_case(&from)).collect()
    } else {
        Vec::new()
    };
    let setup = me.setup.is_some();
    let others = other(me).into_iter().map(|o| o.1).collect();
    let Some(f) = &mut me.face else { return };
    if new {
        f.sender = (from, wrote);
    }
    if !setup {
        f.trail.go(p, name, hue);
    }
    f.others = others;
    f.loom.others(f.others.clone());
    f.loom.knots(f.trail.v.iter().map(|(_, k)| k.clone()).collect(), f.trail.at);
}

/// The folders the thread names beside the open one.
fn other(me: &Mail) -> Vec<(String, String)> {
    me.rail.rows.iter().filter(|r| r.folder != me.folder).take(4).map(|r| (r.folder.clone(), r.label.clone())).collect()
}

/// A reply that was prepared waits under its message: nobody is writing in it.
fn waits(me: &Mail) -> Option<&crate::compose::Compose> {
    me.compose.as_ref().filter(|c| me.open.is_some() && !c.sending && c.focus.is_none() && c.origin.draft_id.is_some() && c.origin.reply_ref.is_some())
}

/// The fog over the reply that waits.
const READY: u32 = 1;

fn written_name(me: &Mail) -> String {
    me.compose.as_ref().map_or(String::new(), |c| if c.origin.reply_ref.is_some() { t("plugin.mail.reader.reply").to_string() } else { c.title.clone() })
}

/// Where what a touch opens hangs from.
pub fn anchor(me: &Mail) -> Option<R> {
    me.face.as_ref().map(|f| (f.touched.0 - 1.0, f.touched.1 - 1.0, 2.0, 2.0))
}

// ---------- What is written ----------

/// Another place is gone to: what is being written stays a draft.
pub fn leave(me: &mut Mail, cx: &mut Cx<Mail>) {
    if me.board && me.compose.as_ref().is_some_and(|c| !c.sending) {
        me.close_compose(cx, false);
    }
}

/// The compose just opened: a reply stays under its message, the rest wants room.
pub fn writes(me: &mut Mail, cx: &mut Cx<Mail>) {
    let whole = me.open.is_some() && me.compose.as_ref().is_some_and(|c| c.origin.reply_ref.is_none() || c.focus != Some(Field::Body));
    if let Some(f) = &mut me.face {
        f.loom.grow(if whole { Some("re") } else { f.loom.grown().filter(|g| *g == "re") });
        me.layout();
        if hidden(me) {
            if let Some(f) = &mut me.face {
                f.loom.grow(Some("re"));
            }
        }
        me.relayout(cx);
    }
}

/// What is being written has no place of its own on the board now.
fn hidden(me: &Mail) -> bool {
    me.compose.as_ref().is_some_and(|c| c.board.is_some_and(|(r, _)| r.2 <= 0.0))
}

/// A widget grew or went back: nobody writes where the words cannot be seen.
fn settle(me: &mut Mail, cx: &mut Cx<Mail>) {
    me.relayout(cx);
    if hidden(me) {
        if let Some(c) = &mut me.compose {
            c.rest();
        }
    }
}

/// Files need their row: the reply grows.
pub fn attached(me: &mut Mail) {
    let grow = me.open.is_some() && me.compose.as_ref().is_some_and(|c| !c.files.is_empty());
    if let Some(f) = me.face.as_mut().filter(|_| grow) {
        f.loom.grow(Some("re"));
        me.layout();
    }
}

/// The compose closed: thrown away, sent, or a draft now.
pub fn written(me: &mut Mail, cx: &mut Cx<Mail>, gen: u64, thrown: bool, sent: bool) {
    let Some(f) = &mut me.face else { return };
    let mine = |p: &Point| matches!(p, Point::Written { gen: g, .. } if *g == gen);
    if sent {
        if let Some((p, k)) = f.trail.v.iter_mut().find(|(p, _)| mine(p)) {
            (*p, *k) = (Point::Sent(gen), Knot { name: t("plugin.mail.toast.sent").into(), hue: TEAL });
        }
    } else if thrown {
        f.trail.drop(mine);
    } else if let Some((Point::Written { draft: Some(id), .. }, _)) = f.trail.v.iter().find(|(p, _)| mine(p)) {
        f.shown.push(id.clone());
    }
    if f.loom.grown() == Some("re") {
        f.loom.grow(None);
    }
    me.relayout(cx);
}

/// What compose `gen` wrote is kept as draft `id`.
pub fn saved(me: &mut Mail, gen: u64, id: &str) {
    let open = me.compose.as_ref().is_some_and(|c| c.gen == gen);
    let Some(f) = &mut me.face else { return };
    for (p, _) in &mut f.trail.v {
        if let Point::Written { gen: g, draft, .. } = p {
            if *g == gen && !id.is_empty() {
                *draft = Some(id.to_string());
            }
        }
    }
    if !open && !id.is_empty() {
        f.shown.push(id.to_string());
    }
}

/// A message went to another folder, or away.
pub fn gone(me: &mut Mail, folder: &str, id: &str) {
    if let Some(f) = &mut me.face {
        f.trail.drop(|p| matches!(p, Point::Letter(a, b) if a == folder && b == id));
    }
}

/// A message was opened: a reply to it that was put away may show again.
pub fn opened(me: &mut Mail, cx: &mut Cx<Mail>) {
    if let Some(f) = &mut me.face {
        f.shown.clear();
    }
    ready(me, cx);
}

/// A draft that answers the open message (the assistant's, or one begun before) waits in
/// the widget of the reply. Nobody is writing in it yet: the keys stay the board's.
pub fn ready(me: &mut Mail, cx: &mut Cx<Mail>) {
    if !me.board || me.compose.is_some() || !me.open.as_ref().is_some_and(|o| o.loaded()) {
        return;
    }
    let (Some(key), Some(acct), Some(f)) = (key_of(me), me.account.as_deref(), &me.face) else { return };
    // One of ours is still being saved: it is not news.
    if f.trail.v.iter().any(|(p, _)| matches!(p, Point::Written { draft: None, to: Some(to), .. } if *to == key)) {
        return;
    }
    let is = |d: &serde_json::Value, k: &str, v: &str| d[k].as_str() == Some(v);
    let all = drafts::list(&me.db, USER, Some(acct)).unwrap_or_default();
    let Some(d) = all.into_iter().find(|d| is(d, "reply_folder", &key.0) && is(d, "reply_uid", &key.1) && !f.shown.iter().any(|s| is(d, "id", s))) else { return };
    take_draft(me, cx, d);
}

fn take_draft(me: &mut Mail, cx: &mut Cx<Mail>, d: serde_json::Value) {
    let id = d["id"].as_str().unwrap_or("").to_string();
    // The same draft is the same point.
    let known = me.face.as_ref().and_then(|f| f.trail.v.iter().find_map(|(p, _)| match p {
        Point::Written { gen, draft: Some(x), .. } if *x == id => Some(*gen),
        _ => None,
    }));
    let last = me.compose_gen;
    if let Some(old) = known {
        me.compose_gen = old.saturating_sub(1);
    }
    let grown = me.face.as_ref().and_then(|f| f.loom.grown());
    me.compose_from_draft(cx, d);
    // It waits where it is: the message stays in sight.
    if let Some(f) = &mut me.face {
        f.loom.grow(grown);
    }
    me.compose_gen = me.compose_gen.max(last);
    if let Some(c) = &mut me.compose {
        c.body.set_selection_offsets(0, 0, &me.text);
        c.rest();
    }
    me.relayout(cx);
}

// ---------- Hands ----------

/// Over the list, the message, the folders, a field or the compose: the pointer is theirs.
fn on_live(me: &Mail, x: f32, y: f32) -> bool {
    if me.compose.as_ref().is_some_and(|c| c.dragging() || c.ac.is_open() || inside(c.card(), x, y)) {
        return true;
    }
    let l = &me.lay;
    let rail = if l.rail.2 > 0.0 { l.rail } else { Default::default() };
    let setup = if me.setup.is_some() { l.setup } else { Default::default() };
    [l.list, l.search, l.reader, rail, setup].into_iter().any(|r| r.2 > 0.0 && inside(r, x, y))
}

/// A touch in the message brings what can be done with it, another one or the wheel sends
/// it away.
fn reach(me: &mut Mail, cx: &mut Cx<Mail>, ev: &Pointer, at: (f32, f32)) {
    let read = me.open.is_some() && inside(me.lay.reader, at.0, at.1);
    let files = me.open.as_ref().is_some_and(|o| !o.attachments.is_empty());
    let Some(f) = me.face.as_mut().filter(|f| f.loom.grown().is_none()) else { return };
    match *ev {
        Pointer::Press { button, .. } => {
            f.down = (read && button == BTN_LEFT && !f.loom.has_tools()).then_some(at);
            f.loom.untouched();
        }
        Pointer::Release { .. } => {
            // Words that were chosen are not a touch.
            if f.down.take().is_some_and(|d| (d.0 - at.0).hypot(d.1 - at.1) < 5.0) {
                f.loom.touched((at.0 - 4.0, at.1 - 4.0, 8.0, 8.0), if files { &["who", "att", "then"] } else { &["who", "then"] });
            }
        }
        Pointer::Scroll { .. } => f.loom.untouched(),
        _ => {}
    }
    for r in f.loom.dirty() {
        cx.mark_area(me.id, r);
    }
}

/// The pointer on the board; false: it is the window's.
pub fn pointer(me: &mut Mail, cx: &mut Cx<Mail>, ev: Pointer) -> bool {
    let (x, y) = match ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } | Pointer::Release { x, y, .. } => (x, y),
        Pointer::Scroll { .. } => me.pointer,
        Pointer::Leave => (-1.0, -1.0),
    };
    let id = me.id;
    let press = matches!(ev, Pointer::Press { .. });
    // The pointer of what is being dragged, or stands over all, stays where it is.
    let over = me.compose.as_ref().is_some_and(|c| c.dragging() || c.ac.is_open());
    if let Some(f) = me.face.as_mut().filter(|_| !press && !over) {
        f.loom.see(&ev);
        for r in f.loom.dirty() {
            cx.mark_area(id, r);
        }
    }
    let live = over || !me.face.as_ref().is_some_and(|f| f.loom.covers(x, y)) && on_live(me, x, y);
    if live {
        reach(me, cx, &ev, (x, y));
    }
    let Some(f) = &mut me.face else { return false };
    if press {
        f.touched = (x, y);
    }
    if live && !f.loom.holding() {
        return false;
    }
    if press && me.focus == Focus::Search {
        me.set_focus(cx, Focus::None);
    }
    let rest = press && me.face.as_ref().is_some_and(|f| f.loom.has_tools() && !f.loom.covers(x, y));
    if let Some(f) = me.face.as_mut().filter(|_| rest) {
        f.loom.untouched();
    }
    if let Pointer::Press { button: BTN_RIGHT, .. } = ev {
        if me.setup.is_none() {
            me.window_ctx(cx, None, x, y);
        }
        return true;
    }
    for h in me.fx.hover(None) {
        me.mark_hit(cx, h);
    }
    let Some(f) = &mut me.face else { return false };
    let grown = f.loom.grown();
    let out = f.loom.pointer(&ev);
    if grown != f.loom.grown() {
        settle(me, cx);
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

/// A key on the board; false: it is the window's. Letters are words for the assistant
/// where nothing is being written; the arrows up and down, Enter, Delete and Ctrl with a
/// letter are Mail's as always.
pub fn key(me: &mut Mail, cx: &mut Cx<Mail>, k: &Key) -> bool {
    let id = me.id;
    let writes = me.compose.as_ref().is_some_and(|c| c.focus.is_some());
    let offers = me.compose.as_ref().is_some_and(|c| c.ac.is_open());
    let over = me.open.is_some();
    let Some(f) = &mut me.face else { return false };
    let along = matches!(k.code, code::LEFT | code::RIGHT);
    let grown = f.loom.grown();
    let mine = if f.loom.takes(k) {
        true
    } else if me.setup.is_some() || offers || me.focus == Focus::Search {
        false
    } else if along && k.alt && !k.ctrl {
        true
    } else if writes {
        // First the reply goes back under its message, then it is put away.
        k.code == code::ESC && over && grown == Some("re")
    } else if k.ctrl {
        false
    } else if k.code == code::ESC {
        if grown.is_none() && !f.loom.has_tools() && me.compose.is_some() {
            leave(me, cx);
            return true;
        }
        grown.is_some() || f.loom.has_tools()
    } else {
        along || k.ch != Some('/') && k.text().is_some_and(|c| !c.is_whitespace())
    };
    if !mine {
        return false;
    }
    let Some(f) = &mut me.face else { return false };
    let Ok(out) = f.loom.key(k) else { return false };
    if grown != f.loom.grown() {
        settle(me, cx);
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

fn done(me: &mut Mail, cx: &mut Cx<Mail>, out: Out<Touch>) {
    match out {
        Out::Press(h, _) => touch(me, cx, h),
        Out::Drag(..) => {}
        Out::Go(i) => travel(me, cx, i),
        Out::Say(s) => ask_chat(&s),
        // The name of this one: all the folders, and what the list shows.
        Out::All => {
            let v = me.window_menu(me.id);
            if let Some(f) = &mut me.face {
                f.loom.everything(&v);
            }
        }
        Out::Run(n) => me.window_menu_run(cx, me.id, n),
        Out::Other(0) => {
            if let Some(f) = &mut me.face {
                if me.open.is_none() && me.compose.is_none() {
                    let r = f.loom.names_area();
                    if f.loom.has_tools() { f.loom.untouched() } else { f.loom.touched(r, &["where", "show"]) }
                    return;
                }
            }
            touch(me, cx, Touch::Back);
        }
        Out::Other(i) => {
            if let Some((name, _)) = other(me).into_iter().nth(i - 1) {
                leave(me, cx);
                me.close_message();
                me.select_folder(cx, &name);
                me.relayout(cx);
            }
        }
    }
}

/// To point `i` of the thread.
fn travel(me: &mut Mail, cx: &mut Cx<Mail>, i: usize) {
    let Some((p, _)) = me.face.as_ref().and_then(|f| f.trail.v.get(i).filter(|_| i != f.trail.at)).cloned() else { return };
    leave(me, cx);
    match p {
        Point::Folder(name) => {
            me.close_message();
            me.select_folder(cx, &name);
        }
        Point::Letter(folder, id) => {
            if key_of(me) != Some((folder.clone(), id.clone())) {
                me.open_message(cx, &folder, &id);
                // The message is what was asked for, not the reply to it.
                leave(me, cx);
            }
        }
        Point::Written { draft, to, .. } => {
            let Some(d) = draft.and_then(|d| drafts::get(&me.db, USER, &d).ok().flatten()) else { return };
            if let Some((folder, id)) = to.filter(|to| key_of(me).as_ref() != Some(to)) {
                me.open_message(cx, &folder, &id);
            }
            leave(me, cx);
            take_draft(me, cx, d);
        }
        Point::Sent(_) => {
            if let Some(name) = me.roles.sent.clone() {
                me.close_message();
                me.select_folder(cx, &name);
            }
        }
    }
    me.relayout(cx);
}

fn touch(me: &mut Mail, cx: &mut Cx<Mail>, h: Touch) {
    match h {
        Touch::Do(a) => me.act(cx, a),
        Touch::Item(id) => me.ctx_action(cx, CtxFor::Message, id),
        Touch::Folder(i) => {
            if let Some(name) = me.rail.rows.get(i).map(|r| r.folder.clone()) {
                me.select_folder(cx, &name);
            }
        }
        Touch::Back => {
            leave(me, cx);
            me.close_message();
            me.relayout(cx);
        }
        Touch::Answer(mode) => me.reply(mode),
        Touch::Propose => ask_about(me, t("lite.mail.replyPrompt")),
        Touch::Calendar => ask_about(me, t("lite.mail.calendarPrompt")),
        Touch::File(i, open) => me.attachment(i, open),
        Touch::WriteTo => {
            let Some(o) = &me.open else { return };
            let name = if o.from == o.from_email { "" } else { &o.from };
            let to = markup::format_address(name, &o.from_email);
            let sig = me.current().map(|a| markup::signature_block(&a.signature_text, &a.signature_html)).unwrap_or_default();
            me.open_compose(cx, Prefill { to, body: markup::initial_body("", &sig, ""), ..Prefill::default() });
        }
        Touch::Find => {
            let Some(from) = me.open.as_ref().map(|o| o.from_email.clone()) else { return };
            leave(me, cx);
            me.close_message();
            me.search.set(&from);
            me.apply_search(cx);
            me.relayout(cx);
        }
        Touch::Trust => {
            if trusted(me) {
                let from = me.open.as_ref().map(|o| o.from_email.to_ascii_lowercase()).unwrap_or_default();
                me.prefs.trusted.retain(|x| *x != from);
                me.save_prefs();
            } else {
                me.press(cx, Hit::TrustSender, 0.0, 0.0, lite_ui::app::BTN_LEFT);
            }
        }
        Touch::Open(folder, id) => me.open_message(cx, &folder, &id),
        Touch::Send => me.send(cx),
        Touch::Mine => {
            if let Some(c) = &mut me.compose {
                c.focus = Some(Field::Body);
                c.body.focused = true;
            }
            writes(me, cx);
        }
    }
    // The widgets show what is on now.
    cx.mark(me.id);
}

/// The assistant is told which message, never its words: it reads them with Mail's tools.
fn ask_about(me: &Mail, what: &str) {
    let (Some((folder, id)), Some(acct)) = (key_of(me), &me.account) else { return };
    ask_chat(&format!("{what} (account: {acct}, folder: {folder}, id: {id})"));
}

fn ask_chat(q: &str) {
    let msg = format!("ask {q}");
    if !lite_ui::app::send("lite-chat", &msg) {
        use std::process::{Command, Stdio};
        let _ = Command::new("lite-chat").arg(&msg).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    }
}

/// The board moves on.
pub fn tick(me: &mut Mail, cx: &mut Cx<Mail>) {
    let id = me.id;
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

pub fn paint(me: &mut Mail, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let Some(mut f) = me.face.take() else { return };
    let title = if me.setup.is_some() {
        t("plugin.mail.app").to_string()
    } else if let Some(o) = &me.open {
        if o.subject.trim().is_empty() { t("plugin.mail.list.noSubject").to_string() } else { o.subject.clone() }
    } else if let Some(c) = &me.compose {
        c.title.clone()
    } else {
        me.current().map_or_else(|| t("plugin.mail.app").to_string(), |a| a.name().to_string())
    };
    let say = me.compose.as_ref().filter(|c| c.focus.is_some()).map_or(String::new(), |c| i18n::tf("plugin.mail.compose.from", &[("email", &c.from)]));
    let mut fogs = Vec::new();
    if let (Some(_), Some(r)) = (waits(me).filter(|_| !hidden(me)), f.loom.body("re", 36.0)) {
        let ways = vec![(t("plugin.mail.compose.send").to_string(), Touch::Send), (t("lite.fog.mine").to_string(), Touch::Mine)];
        fogs.push(Fog { id: READY, at: vec![r], ground: f.loom.look.ground(), hue: PINK, say: t("lite.mail.unsent").to_string(), ways, inside: false });
    }
    f.loom.fogs(fogs);
    let (sender, text) = (&f.sender.1, &mut f.text);
    f.loom.paint(cv, text, &title, &say, |id, p| match id {
        "list" => paint_list(me, p, hits),
        "msg" => paint_message(me, p, hits),
        "re" => paint_reply(me, p),
        "who" => paint_sender(me, p, sender),
        "att" => paint_files(me, p),
        "then" => paint_next(me, p),
        "new" => paint_new(me, p),
        "where" => paint_folders(me, p, hits),
        "show" => paint_show(me, p),
        _ => p.window(|cv, _| me.paint_setup(cv, hits)),
    });
    me.face = Some(f);
}

/// A line to touch, with an icon before it and a number after it.
fn line(p: &mut Pen<Touch>, mark: &str, s: &str, sub: &str, on: bool, h: Touch) {
    let (x, y, w) = (p.pad, p.y, p.inner());
    let weight = if on { Weight::Medium } else { Weight::Regular };
    icon::draw(p.cv, mark, x + 9.0, y + 16.0, 18.0, if on { p.skin.accent } else { p.skin.muted });
    let room = p.text.width(sub, 15.0, Weight::Regular);
    p.text.draw_right(p.cv, sub, x + w, baseline(y, LINE, 15.0), 15.0, Weight::Regular, p.skin.muted);
    p.text.draw_fit(p.cv, s, x + 28.0, baseline(y, LINE, 16.0), 16.0, weight, p.skin.ink, w - 34.0 - room);
    p.hit((x - 6.0, y, w + 12.0, LINE), s, on, h);
    p.y += LINE;
}

/// As many of the small words as there are rows for over `low`.
fn chips(p: &mut Pen<Touch>, v: &[(String, bool, Touch)], low: f32, at_foot: bool) {
    let room = ((p.h - p.pad - low - p.y + 7.0) / CHIPS).floor();
    if room < 1.0 {
        return;
    }
    let mut n = v.len();
    while n > 1 && rows(p.text, &v[..n], p.inner()) > room as usize {
        n -= 1;
    }
    let v: Vec<(&str, bool, Touch)> = v[..n].iter().map(|c| (c.0.as_str(), c.1, c.2.clone())).collect();
    p.chips(&v, at_foot);
}

fn paint_list(me: &mut Mail, p: &mut Pen<Touch>, hits: &mut Vec<(R, Hit)>) {
    let inbox = me.open.is_none() && me.compose.is_none();
    let sub = if !inbox || me.total == 0 { String::new() } else { model::messages_label(me.total) };
    let name = me.list_title();
    if !inbox {
        icon::draw(p.cv, "ui/chevron-left", p.pad + 5.0, p.y + 11.0, 17.0, p.skin.muted);
        p.hit((0.0, 0.0, p.w, HEAD - 4.0), &name, false, Touch::Back);
        let w = p.inner() - 20.0;
        p.text.draw_fit(p.cv, &name, p.pad + 20.0, baseline(p.y, 23.0, 17.0), 17.0, Weight::Medium, p.skin.ink, w);
        p.y += 27.0;
    } else {
        p.title(&name, &sub);
    }
    if me.lay.list.3 <= 0.0 {
        if me.lay.search.2 > 0.0 {
            p.window(|cv, _| me.paint_search(cv, hits, me.lay.search));
            return;
        }
        let at = me.open.as_ref().and_then(|o| me.rows.iter().position(|r| r.id == o.id && r.folder == o.folder));
        if let Some(r) = me.rows.get(at.map_or(0, |i| i + 1)) {
            let top = p.y + 6.0;
            for (k, s) in [&r.from, &r.subject].into_iter().enumerate() {
                let (weight, ink) = if k == 0 { (Weight::Medium, p.skin.ink) } else { (Weight::Regular, p.skin.muted) };
                p.text.draw_fit(p.cv, s, p.pad, baseline(top + k as f32 * 24.0, 24.0, 16.0), 16.0, weight, ink, p.inner());
            }
            p.hit((0.0, top, p.w, 50.0), &format!("{}, {}", r.from, r.subject), false, Touch::Open(r.folder.clone(), r.id.clone()));
        }
        return;
    }
    p.window(|cv, _| {
        if me.lay.search.2 > 0.0 {
            me.paint_search(cv, hits, me.lay.search);
        }
        me.paint_list(cv, hits);
    });
}

fn paint_message(me: &mut Mail, p: &mut Pen<Touch>, hits: &mut Vec<(R, Hit)>) {
    if let Some(o) = &me.open {
        let to = o.details.iter().find(|d| d.0 == "plugin.mail.reader.toLabel").map(|d| i18n::tf("plugin.mail.reader.to", &[("to", &d.1)])).unwrap_or_default();
        p.title(&model::format_full_date(&o.date), &to);
    }
    p.window(|cv, _| me.paint_reader(cv, hits));
}

fn paint_reply(me: &mut Mail, p: &mut Pen<Touch>) {
    if let Some(c) = &me.compose {
        let ready = me.open.is_some() && c.origin.draft_id.is_some();
        let sub = if ready { t("plugin.mail.compose.draftTitle").to_string() } else if me.open.is_some() { c.to.text().trim_end_matches([',', ' ']).to_string() } else { String::new() };
        p.title(&written_name(me), if hidden(me) { "" } else { &sub });
        if hidden(me) {
            p.y += 4.0;
            p.words(&c.body.text().lines().take_while(|l| !l.is_empty()).collect::<Vec<_>>().join(" "), 16.0, p.pad);
            return;
        }
        p.window(|cv, text| {
            if let Some(c) = &mut me.compose {
                c.paint(cv, text);
            }
        });
        return;
    }
    p.title(t("plugin.mail.reader.reply"), "");
    let v = [
        chip(t("lite.mail.propose"), Touch::Propose),
        chip(t("plugin.mail.reader.replyAll"), Touch::Answer(Mode::ReplyAll)),
        chip(t("plugin.mail.reader.forward"), Touch::Answer(Mode::Forward)),
    ];
    // Where one begins to write; the rest under it.
    let n = rows(p.text, &v, p.inner()) as f32;
    let top = p.y + 4.0;
    let tall = (p.h - p.pad - n * CHIPS - top).min(if p.big { f32::MAX } else { 150.0 });
    let r = (p.pad - 4.0, top, p.inner() + 8.0, tall.max(30.0));
    fill_rrect(p.cv, r.0, r.1, r.2, r.3, 14.0, p.skin.line);
    let base = baseline(r.1, if r.3 > 60.0 { 44.0 } else { r.3 }, 16.0);
    p.text.draw_fit(p.cv, t("plugin.mail.compose.bodyPlaceholder"), r.0 + 14.0, base, 16.0, Weight::Regular, p.skin.muted, r.2 - 28.0);
    p.hit(r, t("plugin.mail.compose.bodyPlaceholder"), false, Touch::Answer(Mode::Reply));
    p.y = r.1 + r.3 + 7.0;
    chips(p, &v, 0.0, true);
}

fn paint_sender(me: &mut Mail, p: &mut Pen<Touch>, wrote: &[Row]) {
    let Some(o) = &me.open else { return };
    let count = if wrote.is_empty() { String::new() } else if wrote.len() == LATEST { format!("{LATEST}+") } else { model::messages_label(wrote.len() as i64) };
    p.title(t("lite.mail.writer"), if p.big { &count } else { "" });
    let name = if o.from.trim().is_empty() { t("plugin.mail.list.unknownSender") } else { o.from.as_str() };
    p.number(name);
    if !p.big {
        p.foot(if count.is_empty() { &o.from_email } else { &count }, 0.0);
        return;
    }
    if o.from_email != name {
        p.words(&o.from_email, 16.0, p.pad);
    }
    for (k, v) in &o.details {
        if p.y + 24.0 < p.h - p.pad {
            p.text.draw_fit(p.cv, &format!("{} {v}", t(k)), p.pad, baseline(p.y, 24.0, 15.0), 15.0, Weight::Regular, p.skin.muted, p.inner());
            p.y += 24.0;
        }
    }
    p.y += 8.0;
    let v = [
        chip(t("plugin.mail.toolbar.newMessage"), Touch::WriteTo),
        chip(t("plugin.mail.search.label"), Touch::Find),
        (t("plugin.mail.reader.trustSender").to_string(), trusted(me), Touch::Trust),
    ];
    chips(p, &v, 0.0, false);
    p.y += 6.0;
    for r in wrote {
        if p.y + LINE > p.h - p.pad {
            break;
        }
        let on = r.folder == o.folder && r.id == o.id;
        let subject = if r.subject.trim().is_empty() { t("plugin.mail.list.noSubject") } else { &r.subject };
        line(p, "ui/mail", subject, &model::format_when(&r.date, chrono::Utc::now()), on, Touch::Open(r.folder.clone(), r.id.clone()));
    }
}

fn paint_files(me: &mut Mail, p: &mut Pen<Touch>) {
    let Some(o) = &me.open else { return };
    let n = o.attachments.len();
    let of = |i: usize| [chip(t("plugin.mail.reader.openAttachment"), Touch::File(i, true)), chip(t("plugin.mail.reader.saveAttachment"), Touch::File(i, false))];
    p.title(&cap(t("plugin.mail.reader.attachment")), &if n > 1 { n.to_string() } else { String::new() });
    if !p.big {
        if let Some(a) = o.attachments.first() {
            let both = of(0);
            // The second word may be a long one: then one touch opens, the grown widget saves.
            let v = if rows(p.text, &both, p.inner()) as f32 * CHIPS + 24.0 > p.h - p.pad - p.y { &both[..1] } else { &both[..] };
            let low = rows(p.text, v, p.inner()) as f32 * CHIPS;
            p.words(&a.label, 16.0, p.pad + low);
            chips(p, v, 0.0, true);
        }
        return;
    }
    p.y += 6.0;
    for (i, a) in o.attachments.iter().enumerate() {
        let v = of(i);
        if p.y + 28.0 + rows(p.text, &v, p.inner()) as f32 * CHIPS > p.h - p.pad {
            break;
        }
        p.text.draw_fit(p.cv, &a.label, p.pad, baseline(p.y, 26.0, 16.0), 16.0, Weight::Regular, p.skin.ink, p.inner());
        p.y += 30.0;
        chips(p, &v, 0.0, false);
        p.y += 10.0;
    }
}

/// What is done with the message once it is read.
fn next_chips(me: &Mail, all: bool) -> Chips {
    let Some(o) = &me.open else { return Vec::new() };
    let mut v = Vec::new();
    if me.roles.role(&o.folder) != "archive" {
        v.push(chip(t("plugin.mail.reader.archive"), Touch::Do(Act::Archive)));
    }
    v.push((t("plugin.mail.reader.star").to_string(), o.flagged, Touch::Do(Act::Star)));
    v.push(chip(t("plugin.mail.reader.delete"), Touch::Do(Act::Delete)));
    if all {
        v.push(chip(t("plugin.mail.reader.markUnread"), Touch::Item(cm::UNREAD)));
        v.push(chip(t("lite.mail.calendar"), Touch::Calendar));
    }
    v
}

fn paint_next(me: &mut Mail, p: &mut Pen<Touch>) {
    p.title(t("lite.mail.next"), "");
    p.y += 4.0;
    let v = next_chips(me, p.big);
    if !p.big {
        chips(p, &v, 42.0, false);
        p.button(t("lite.mail.calendar"), false, Touch::Calendar);
        return;
    }
    chips(p, &v, 0.0, false);
    let Some(o) = &me.open else { return };
    let to: Chips = me.folders.iter().enumerate().filter(|(_, f)| f.name != o.folder).map(|(i, f)| chip(&model::folder_label(&f.name), Touch::Item(cm::MOVE + i as u32))).collect();
    if !to.is_empty() {
        p.y += 8.0;
        p.title(t("plugin.mail.reader.moveTo"), "");
        // Too many for the widget: the menu has them all.
        if rows(p.text, &to, p.inner()) as f32 * CHIPS > p.h - p.pad - p.y {
            p.y += 2.0;
            chips(p, &to, CHIPS, false);
            p.chips(&[(t("plugin.mail.reader.more"), false, Touch::Do(Act::More))], false);
        } else {
            chips(p, &to, 0.0, false);
        }
    }
}

fn paint_new(me: &mut Mail, p: &mut Pen<Touch>) {
    let unread: i64 = me.folders.iter().find(|f| f.name.eq_ignore_ascii_case("inbox")).map_or(0, |f| f.unread);
    p.title(t("plugin.mail.widget.unread"), "");
    p.number(&unread.to_string());
    p.round(Mark::Icon("ui/pencil"), t("plugin.mail.toolbar.newMessage"), Touch::Do(Act::New));
}

fn paint_folders(me: &mut Mail, p: &mut Pen<Touch>, hits: &mut Vec<(R, Hit)>) {
    if p.big {
        p.title(t("plugin.mail.bar.accounts"), "");
        p.window(|cv, _| me.paint_rail(cv, hits));
        return;
    }
    let state = me.current().map_or("", |a| if a.verified { t("plugin.mail.status.connected") } else { t("plugin.mail.status.notVerified") });
    p.title(me.current().map_or("", |a| a.name()), state);
    p.y += 2.0;
    for (i, r) in me.rail.rows.iter().enumerate() {
        if p.y + LINE > p.h - 8.0 {
            break;
        }
        let n = if r.count > 0 { r.count.to_string() } else { String::new() };
        line(p, r.icon, &r.label, &n, me.query.is_empty() && r.folder == me.folder, Touch::Folder(i));
    }
}

fn paint_show(me: &mut Mail, p: &mut Pen<Touch>) {
    p.title(t("lite.mail.show"), "");
    p.y += 4.0;
    let mut v: Chips = vec![
        (t("plugin.mail.list.unreadOnly").to_string(), me.filter == Filter::Unread, Touch::Do(Act::Unread)),
        (t("plugin.mail.list.starredOnly").to_string(), me.filter == Filter::Flagged, Touch::Do(Act::Starred)),
        (t("plugin.mail.list.conversations").to_string(), me.threads, Touch::Do(Act::Threads)),
    ];
    if p.big {
        v.push(chip(t("plugin.mail.ctx.markAllRead"), Touch::Item(cm::MARK_ALL)));
        v.push(chip(t("plugin.mail.toolbar.accounts"), Touch::Do(Act::Accounts)));
    }
    // Over the round button, or beside it where the widget is wide and low.
    if p.h - p.pad - 48.0 - p.y < CHIPS {
        let w = p.w;
        p.w -= 54.0;
        chips(p, &v, 0.0, false);
        p.w = w;
    } else {
        chips(p, &v, 48.0, false);
    }
    match me.syncing {
        Some(at) => {
            let (x, y) = (p.w - p.pad - 23.0, p.h - p.pad - 23.0);
            feedback::spinner(p.cv, x, y, 26.0, feedback::spinner_angle(at.elapsed()), p.skin.accent);
        }
        None => p.round(Mark::Icon("ui/refresh"), t("plugin.mail.toolbar.sync"), Touch::Do(Act::Sync)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn letter(id: &str) -> Point {
        Point::Letter("INBOX".into(), id.into())
    }

    #[test]
    fn a_place_seen_before_is_gone_to_and_a_new_one_follows() {
        let mut t = Trail::default();
        t.go(Point::Folder("INBOX".into()), "Inbox".into(), GREEN);
        t.go(letter("1"), String::new(), BLUE);
        t.go(letter("1"), "Lunch".into(), BLUE);
        t.go(letter("2"), "Bill".into(), BLUE);
        assert_eq!((t.v.len(), t.at), (3, 2));
        assert_eq!(t.v[1].1.name, "Lunch", "the subject came later");
        t.go(Point::Folder("INBOX".into()), "Inbox".into(), GREEN);
        assert_eq!((t.v.len(), t.at), (3, 0), "what was read stays ahead");
        t.go(letter("3"), "News".into(), BLUE);
        assert_eq!((t.v.len(), t.at), (2, 1), "a new way takes the place of the old one");
    }

    #[test]
    fn what_is_gone_leaves_the_thread() {
        let mut t = Trail::default();
        t.go(Point::Folder("INBOX".into()), "Inbox".into(), GREEN);
        t.go(letter("1"), "A".into(), BLUE);
        t.go(Point::Written { gen: 4, draft: None, to: None }, "Reply".into(), PINK);
        t.go(Point::Written { gen: 4, draft: Some("d".into()), to: None }, "Reply".into(), PINK);
        assert_eq!(t.v.len(), 3, "a saved draft is the same point");
        t.drop(|p| *p == letter("1"));
        assert_eq!((t.v.len(), t.at), (2, 1));
        t.drop(|p| matches!(p, Point::Written { .. }));
        assert_eq!((t.v.len(), t.at), (1, 0));
    }

    #[test]
    fn every_name_is_in_the_catalog() {
        i18n::load("lite-mail", include_str!("../i18n/en.json"));
        for k in ["writer", "next", "calendar", "propose", "calendarPrompt", "replyPrompt", "show", "unsent"] {
            let key = format!("lite.mail.{k}");
            assert_ne!(i18n::t(Box::leak(key.clone().into_boxed_str())), key);
        }
        assert_eq!(cap("élan vital"), "Élan vital");
    }
}
