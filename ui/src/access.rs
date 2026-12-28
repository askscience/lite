//! What is on a surface, as a tree of roles and names: buttons, fields, rows,
//! lists, dialogs. The keyboard moves on it ([`crate::nav`]), and it is what a
//! screen reader needs, which can be built on the same tree.
//!
//! Nobody builds the tree by hand. lite-ui's controls say what they are while they
//! paint, only on a canvas that asks for it: the runtime asks during a repaint of
//! the whole surface once the keyboard is used to move around, and never else. A
//! control that is painted costs one test of a flag then, and nothing is kept.
//!
//! What an app draws by itself joins the tree in one of three ways:
//!
//! - it is lit under the pointer with [`crate::widgets::highlight`], or its ground is
//!   one of [`crate::data`]'s: nothing to do;
//! - the app names it while painting: `access::add(cv, r, || Info::button("Play"))`;
//! - the app hands over the hit list it keeps ([`crate::app::App::targets`]).
//!
//! Names come from the control's label; a control that has none is named by the text
//! painted inside it, and an icon alone by its icon.
//!
//! ```text
//! Window
//! ├─ Button "New note"
//! ├─ Search field, value "gro"
//! ├─ List (offset 120 of 900)
//! │  ├─ Row "Groceries", selected
//! │  └─ Row "Growth plan"
//! └─ Dialog                       (what is outside it cannot be reached)
//!    ├─ Button "Cancel"
//!    └─ Button "Delete"
//! ```

use crate::canvas::Canvas;
use crate::geom::{contains, inflate, overlaps, R};

/// What a node is. The names follow the roles of AT-SPI and ARIA.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Role {
    // Things that hold others.
    /// Asks something over everything else: only what it holds can be reached.
    Dialog,
    /// A list of actions or choices over everything else, like [`Role::Dialog`].
    Menu,
    /// A part that scrolls.
    Scroll,
    /// Things that belong together: a form's group, a toolbar, a card over the page.
    Group,
    // Things to use.
    Button,
    /// An on/off switch or a check box ([`Info::on`]).
    Switch,
    /// One of a few choices side by side (a tab, a segment).
    Choice,
    /// A line of a [`Role::Menu`].
    MenuItem,
    /// A row of a list, or a tile of a grid.
    Row,
    /// Opens a list of choices.
    Select,
    Slider,
    /// A one-line text field.
    Field,
    /// An editor of several lines.
    Text,
    /// A number with its own keys (up, down, digits).
    Spin,
    /// Something to press, painted by the app: nothing more is known.
    Item,
    /// A part of the app with keys of its own (a sheet's cells, a map): the
    /// keyboard stops on it and the keys go to the app.
    Area,
}

impl Role {
    /// Holds other nodes, and is never a stop of the keyboard.
    pub fn holds(self) -> bool {
        matches!(self, Role::Dialog | Role::Menu | Role::Scroll | Role::Group)
    }

    /// Takes the typing once pressed.
    pub fn types(self) -> bool {
        matches!(self, Role::Field | Role::Text | Role::Spin)
    }

    /// One of several of the same kind: Tab stops once on all of them, the arrows
    /// move among them.
    pub fn one_of(self) -> bool {
        matches!(self, Role::Choice | Role::MenuItem | Role::Row)
    }
}

/// What a control says of itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub role: Option<Role>,
    /// The label. Empty: the text painted inside.
    pub name: String,
    /// The catalog name of its icon (`ui/trash`), which stands for a missing name.
    pub icon: String,
    /// On, chosen, selected; a field: has the typing.
    pub on: bool,
    pub disabled: bool,
    /// A slider: 0 to 1. A scrolling part: how far down it is, in pixels.
    pub value: f32,
    /// A scrolling part: how far down it can go, in pixels.
    pub max: f32,
    /// A scrolling part that glides now.
    pub moving: bool,
}

impl Info {
    pub fn new(role: Role, name: &str) -> Info {
        Info { role: Some(role), name: name.to_string(), ..Info::default() }
    }

    pub fn button(name: &str) -> Info {
        Info::new(Role::Button, name)
    }

    pub fn on(self, on: bool) -> Info {
        Info { on, ..self }
    }

    pub fn disabled(self, disabled: bool) -> Info {
        Info { disabled, ..self }
    }

    pub fn icon(self, icon: &str) -> Info {
        Info { icon: icon.to_string(), ..self }
    }

    pub fn value(self, value: f32) -> Info {
        Info { value, ..self }
    }
}

/// A node of the tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub role: Role,
    pub info: Info,
    /// Where it is on the surface.
    pub rect: R,
    /// The part of `rect` that shows (a list cuts its rows).
    pub seen: R,
    /// The node that holds it, by its place in [`Tree::nodes`]; `None`: the surface.
    pub parent: Option<usize>,
}

/// The nodes of a surface, in the order they were painted (what is over comes later).
#[derive(Clone, Debug, Default)]
pub struct Tree {
    pub nodes: Vec<Node>,
    /// Texts and icons painted, until they have named the nodes ([`Tree::name`]).
    words: Vec<Word>,
    icons: Vec<Word>,
}

/// Strings painted while a tree is made: they name what has no name.
#[derive(Clone, Debug)]
struct Word {
    at: (f32, f32),
    s: String,
}

/// A tree being made. The canvas points to it through a thread's cell: it is
/// alive from [`begin`] to [`end`].
#[derive(Default)]
struct Making {
    nodes: Vec<Node>,
    words: Vec<Word>,
    /// Icons painted: their names stand for a control that has neither name nor text.
    icons: Vec<Word>,
    /// A veil was painted: the next card is a dialog.
    veiled: bool,
    /// Controls inside another one do not count while it is over 0.
    quiet: u32,
}

thread_local! {
    static MAKING: std::cell::RefCell<Making> = std::cell::RefCell::new(Making::default());
    /// A menu was painted since the runtime last looked ([`menu_seen`]).
    static MENU: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Two rectangles of one and the same thing: its ground may be a little larger or
/// smaller than what it holds.
fn same(a: R, b: R) -> bool {
    let near = |x: f32, y: f32| (x - y).abs() <= 8.0;
    near(a.0, b.0) && near(a.1, b.1) && near(a.0 + a.2, b.0 + b.2) && near(a.1 + a.3, b.1 + b.3)
}

fn cut(a: R, b: R) -> R {
    let (x0, y0) = (a.0.max(b.0), a.1.max(b.1));
    let (x1, y1) = ((a.0 + a.2).min(b.0 + b.2), (a.1 + a.3).min(b.1 + b.3));
    (x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

/// Says what is painted in `r`. Costs one test when nobody asks.
#[inline]
pub fn add(cv: &Canvas, r: R, info: impl FnOnce() -> Info) {
    if cv.asks() {
        put(cv, r, info());
    } else if crate::written::phone() {
        crate::written::seen(cv, r, &info());
    }
}

#[cold]
fn put(cv: &Canvas, r: R, info: Info) {
    crate::written::seen(cv, r, &info);
    let role = info.role.unwrap_or(Role::Item);
    let (rect, clip) = cv.on_surface(r);
    let seen = cut(rect, clip);
    if seen.2 < 1.0 || seen.3 < 1.0 {
        return;
    }
    MAKING.with(|m| {
        let m = &mut *m.borrow_mut();
        if m.quiet > 0 && !role.holds() {
            return;
        }
        let node = Node { role, info, rect, seen, parent: None };
        // The ground of a control and the control itself are one thing: the one that
        // says more stays.
        if !role.holds() {
            let last = m.nodes.len().saturating_sub(6);
            if let Some(i) = (last..m.nodes.len()).rev().find(|&i| !m.nodes[i].role.holds() && same(m.nodes[i].rect, rect)) {
                if m.nodes[i].role == role {
                    // The same control told twice: the one with a name.
                    let old = &mut m.nodes[i].info;
                    old.on |= node.info.on;
                    if old.name.is_empty() {
                        old.name = node.info.name;
                    }
                    if old.icon.is_empty() {
                        old.icon = node.info.icon;
                    }
                } else if role == Role::Item || (role == Role::Row && m.nodes[i].role != Role::Item) {
                    m.nodes[i].info.on |= node.info.on;
                } else if m.nodes[i].role == Role::Item || m.nodes[i].role == Role::Row {
                    m.nodes[i] = node;
                } else {
                    m.nodes.push(node);
                }
                return;
            }
        }
        m.nodes.push(node);
    });
}

/// Keeps what is painted while it lives out of the tree ([`quiet`]).
pub struct Quiet(bool);

impl Drop for Quiet {
    fn drop(&mut self) {
        if self.0 {
            MAKING.with(|m| m.borrow_mut().quiet -= 1);
        }
    }
}

/// Until the value goes, controls painted are parts of one that was added already.
#[inline]
pub fn quiet(cv: &Canvas) -> Quiet {
    let on = cv.asks();
    if on {
        MAKING.with(|m| m.borrow_mut().quiet += 1);
    }
    Quiet(on)
}

/// Text painted at (`x`, `y`), its baseline.
#[inline]
pub(crate) fn word(cv: &Canvas, s: &str, x: f32, y: f32, size: f32) {
    if cv.asks() {
        put_word(cv, s, x, y, size);
    }
}

#[cold]
fn put_word(cv: &Canvas, s: &str, x: f32, y: f32, size: f32) {
    let (r, clip) = cv.on_surface((x, y - size * 0.7, 1.0, size * 0.7));
    if !overlaps(r, clip) || s.trim().is_empty() {
        return;
    }
    MAKING.with(|m| m.borrow_mut().words.push(Word { at: (r.0, r.1 + r.3 / 2.0), s: s.to_string() }));
}

/// Icon `name` painted around (`x`, `y`).
#[inline]
pub(crate) fn glyph(cv: &Canvas, name: &str, x: f32, y: f32) {
    if cv.asks() {
        let (r, _) = cv.on_surface((x, y, 0.0, 0.0));
        MAKING.with(|m| m.borrow_mut().icons.push(Word { at: (r.0, r.1), s: name.to_string() }));
    }
}

/// The window was dimmed: the next card is a dialog.
#[inline]
pub(crate) fn veil(cv: &Canvas) {
    if cv.asks() {
        MAKING.with(|m| m.borrow_mut().veiled = true);
    }
}

/// A card was painted: it hides what is under it, and is a dialog over a veil.
#[inline]
pub fn card(cv: &Canvas, r: R) {
    if cv.asks() {
        let dialog = MAKING.with(|m| std::mem::take(&mut m.borrow_mut().veiled));
        if dialog {
            bury(cv, r);
        }
        put(cv, r, Info::new(if dialog { Role::Dialog } else { Role::Group }, ""));
    }
}

/// A dialog covers `r`: the texts and icons under it are not on screen any more, and must
/// not name what the dialog holds.
#[cold]
fn bury(cv: &Canvas, r: R) {
    let (r, _) = cv.on_surface(r);
    MAKING.with(|m| {
        let m = &mut *m.borrow_mut();
        m.words.retain(|w| !holds_point(r, w.at));
        m.icons.retain(|w| !holds_point(r, w.at));
    });
    crate::trace::bury(r);
}

/// A menu is on the surface: the arrows go to it even before the keyboard was used
/// to move around. `first` is its first row shown, `more` how many it can scroll by.
#[inline]
pub(crate) fn menu(cv: &Canvas, r: R, first: usize, more: usize) {
    MENU.with(|m| m.set(true));
    add(cv, r, || Info { value: first as f32, max: more as f32, ..Info::new(Role::Menu, "") });
}

/// Whether a menu was painted since the last call.
pub(crate) fn menu_seen() -> bool {
    MENU.with(|m| m.replace(false))
}

thread_local! {
    static ELSEWHERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The keyboard is on another control than the field with the typing: the field
/// is painted at rest.
#[inline]
pub fn elsewhere() -> bool {
    ELSEWHERE.with(|e| e.get())
}

pub(crate) fn set_elsewhere(on: bool) -> bool {
    ELSEWHERE.with(|e| e.replace(on))
}

/// Starts a tree: the canvas painted next must be told to ask ([`Canvas::ask`]).
pub(crate) fn begin() {
    MAKING.with(|m| *m.borrow_mut() = Making::default());
}

/// The tree of what was painted since [`begin`], its nameless controls not named yet
/// ([`Tree::name`]).
pub(crate) fn end() -> Tree {
    let made = MAKING.with(|m| std::mem::take(&mut *m.borrow_mut()));
    Tree { words: made.words, icons: made.icons, ..Tree::from_nodes(made.nodes) }
}

fn center(r: R) -> (f32, f32) {
    (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0)
}

fn area(r: R) -> f32 {
    r.2 * r.3
}

fn holds_point(r: R, p: (f32, f32)) -> bool {
    crate::geom::inside(r, p.0, p.1)
}

impl Tree {
    /// Finds who holds whom.
    fn from_nodes(mut nodes: Vec<Node>) -> Tree {
        // The smallest holder around a node. One painted later is over it and does not
        // hold it, but for a scrolling part, whose bar comes after its content.
        for i in 0..nodes.len() {
            let r = nodes[i].seen;
            let c = center(r);
            let fits = |j: usize| {
                let h = &nodes[j];
                h.role.holds() && j != i && (j < i || h.role == Role::Scroll) && holds_point(h.rect, c) && (area(h.rect), i) > (area(nodes[i].rect), j)
            };
            // What a dialog covers holds nothing of the dialog's.
            let floor = nodes[..i].iter().rposition(|n| n.role == Role::Dialog && holds_point(n.rect, c)).unwrap_or(0);
            let parent = (floor..nodes.len()).filter(|&j| fits(j)).min_by(|&a, &b| area(nodes[a].rect).total_cmp(&area(nodes[b].rect)).then(b.cmp(&a)));
            nodes[i].parent = parent;
        }
        Tree { nodes, ..Tree::default() }
    }

    /// Names what has no name: a text names the smallest control it is in, then an
    /// icon stands for one without a text.
    pub(crate) fn name(&mut self) {
        let words = std::mem::take(&mut self.words);
        for w in &words {
            let Some(i) = self.smallest_at(w.at) else { continue };
            let name = &mut self.nodes[i].info.name;
            if (name.is_empty() || name.starts_with('\u{0}')) && name.len() < 160 {
                // Marked while it grows: a label given by the control never does.
                name.push(if name.is_empty() { '\u{0}' } else { ' ' });
                name.push_str(&w.s);
            }
        }
        for n in &mut self.nodes {
            if n.info.name.starts_with('\u{0}') {
                n.info.name.remove(0);
            }
        }
        self.name_switches(&words);
        for w in std::mem::take(&mut self.icons) {
            if let Some(i) = self.smallest_at(w.at).filter(|&i| self.nodes[i].info.icon.is_empty()) {
                self.nodes[i].info.icon = w.s;
            }
        }
    }

    /// A switch has its label beside it: the first line at its left, in no other control
    /// but the row that holds both.
    fn name_switches(&mut self, words: &[Word]) {
        for i in 0..self.nodes.len() {
            let n = &self.nodes[i];
            if n.role != Role::Switch || !n.info.name.is_empty() {
                continue;
            }
            let (r, c) = (n.rect, center(n.rect));
            // Several in a row are marks of something (days): no line beside them is theirs.
            if self.nodes.iter().enumerate().any(|(j, o)| j != i && o.role == Role::Switch && o.rect.1 < r.1 + r.3 && r.1 < o.rect.1 + o.rect.3) {
                continue;
            }
            let beside = |w: &&Word| w.at.0 < r.0 && (w.at.1 - c.1).abs() < r.3 && self.smallest_at(w.at).map_or(true, |h| holds_point(self.nodes[h].rect, c));
            let Some(first) = words.iter().filter(beside).map(|w| w.at.1).min_by(f32::total_cmp) else { continue };
            let label: Vec<&str> = words.iter().filter(beside).filter(|w| (w.at.1 - first).abs() < 2.0).map(|w| w.s.trim()).collect();
            self.nodes[i].info.name = label.join(" ");
        }
    }

    /// The smallest control at `p`.
    fn smallest_at(&self, p: (f32, f32)) -> Option<usize> {
        (0..self.nodes.len()).filter(|&i| !self.nodes[i].role.holds() && holds_point(self.nodes[i].rect, p)).min_by(|&a, &b| area(self.nodes[a].rect).total_cmp(&area(self.nodes[b].rect)))
    }

    /// The dialog or menu everything else waits for.
    pub fn modal(&self) -> Option<usize> {
        self.nodes.iter().rposition(|n| matches!(n.role, Role::Dialog | Role::Menu))
    }

    fn inside_of(&self, i: usize, holder: usize) -> bool {
        let mut at = self.nodes[i].parent;
        while let Some(p) = at {
            if p == holder {
                return true;
            }
            at = self.nodes[p].parent;
        }
        false
    }

    /// The nodes the keyboard can go to, in reading order: rows from the top, each
    /// from the left, a holder's own before what follows it.
    pub fn order(&self) -> Vec<usize> {
        let modal = self.modal();
        // A submenu does not close off the menu it came from.
        let menus: Vec<usize> = match modal {
            Some(m) if self.nodes[m].role == Role::Menu => {
                let start = self.nodes[..m].iter().rposition(|n| n.role == Role::Dialog).map_or(0, |d| d + 1);
                (start..=m).filter(|&i| self.nodes[i].role == Role::Menu).collect()
            }
            Some(m) => vec![m],
            None => Vec::new(),
        };
        let free = |i: usize| -> bool {
            let n = &self.nodes[i];
            if n.role.holds() || n.info.disabled {
                return false;
            }
            if modal.is_some() && !menus.iter().any(|&m| self.inside_of(i, m)) {
                return false;
            }
            // Under a card painted later.
            let c = center(n.seen);
            !self.nodes[i + 1..].iter().any(|o| matches!(o.role, Role::Group | Role::Dialog | Role::Menu) && holds_point(o.rect, c) && !contains(n.rect, o.rect))
        };
        let nodes: Vec<usize> = (0..self.nodes.len()).filter(|&i| free(i)).collect();
        let mut out = Vec::with_capacity(nodes.len());
        self.read(None, &nodes, &mut out);
        out
    }

    /// Reads what `holder` holds: its own nodes and its holders as blocks.
    fn read(&self, holder: Option<usize>, free: &[usize], out: &mut Vec<usize>) {
        let mut blocks: Vec<(R, usize)> = Vec::new();
        for &i in free {
            // The child of `holder` this node is, or is in.
            let mut at = i;
            loop {
                match self.nodes[at].parent {
                    p if p == holder => break,
                    Some(p) => at = p,
                    None => break,
                }
            }
            if self.nodes[at].parent == holder && !blocks.iter().any(|b| b.1 == at) {
                blocks.push((self.nodes[at].seen, at));
            }
        }
        let mut order = Vec::with_capacity(blocks.len());
        xy_cut(blocks, true, &mut order);
        for b in order {
            if self.nodes[b].role.holds() {
                let own: Vec<usize> = free.iter().copied().filter(|&i| self.inside_of(i, b)).collect();
                self.read(Some(b), &own, out);
            } else {
                out.push(b);
            }
        }
    }

    /// The nodes the arrows move among when the keyboard is on `i`: the others of its
    /// kind beside it. Only `i` when it stands alone.
    pub fn group(&self, order: &[usize], i: usize) -> Vec<usize> {
        let n = &self.nodes[i];
        let like = |o: &Node| {
            o.role == n.role && o.parent == n.parent && {
                let (a, b) = (o.rect, n.rect);
                match n.role {
                    // One strip.
                    Role::Choice => (a.1 - b.1).abs() < 2.0 && (a.3 - b.3).abs() < 2.0,
                    Role::MenuItem => true,
                    // The same column or the same tile.
                    _ => (a.0 - b.0).abs() < 2.0 && (a.2 - b.2).abs() < 2.0 || ((a.2 - b.2).abs() < 2.0 && (a.3 - b.3).abs() < 2.0),
                }
            }
        };
        if !n.role.one_of() && n.role != Role::Item {
            return vec![i];
        }
        let all: Vec<usize> = order.iter().copied().filter(|&o| like(&self.nodes[o])).collect();
        // Unknown things are a list only when there are several.
        if n.role == Role::Item && all.len() < 3 {
            return vec![i];
        }
        all
    }

    /// The scrolling part that holds `i`.
    pub fn scroll_of(&self, i: usize) -> Option<usize> {
        let mut at = self.nodes[i].parent;
        while let Some(p) = at {
            if self.nodes[p].role == Role::Scroll {
                return Some(p);
            }
            at = self.nodes[p].parent;
        }
        None
    }

    /// Where a press on `i` lands on it and not on something it holds (the button at a
    /// row's end). A field is pressed at its end, where the cursor goes.
    pub fn press_at(&self, i: usize) -> (f32, f32) {
        let n = &self.nodes[i];
        let (x, y, w, h) = n.seen;
        let tries: &[(f32, f32)] = match n.role {
            Role::Field => &[(0.96, 0.5), (0.9, 0.5), (0.5, 0.5), (0.1, 0.5)],
            _ => &[(0.5, 0.5), (0.25, 0.5), (0.1, 0.5), (0.75, 0.5), (0.5, 0.15), (0.5, 0.85), (0.02, 0.5)],
        };
        let free = |p: (f32, f32)| !self.nodes.iter().enumerate().any(|(j, o)| j != i && !o.role.holds() && holds_point(o.rect, p) && area(o.rect) < area(n.rect));
        tries.iter().map(|t| (x + w * t.0, y + h * t.1)).find(|&p| free(p)).unwrap_or_else(|| center(n.seen))
    }

    /// Adds a control the painting did not tell of: an area of an app's hit list.
    /// One that is there already, holds others or is larger than a control is left.
    /// `view` is what cuts it: the list it scrolls in, or the surface.
    pub fn target(&mut self, r: R, role: Role, view: R, surface: (f32, f32)) {
        let seen = cut(r, view);
        let big = r.2 > surface.0 * 0.9 && r.3 > surface.1 * 0.4;
        if big || seen.2 < 4.0 || seen.3 < 4.0 {
            return;
        }
        let known = self.nodes.iter().any(|n| !n.role.holds() && (same(n.rect, r) || same(n.seen, r)));
        let around = self.nodes.iter().any(|n| !n.role.holds() && contains(inflate(r, 1.0), n.seen));
        if known || around || self.nodes.iter().any(|n| matches!(n.role, Role::Dialog | Role::Menu) && same(n.rect, r)) {
            return;
        }
        let c = center(seen);
        let parent = (0..self.nodes.len()).filter(|&j| self.nodes[j].role.holds() && holds_point(self.nodes[j].rect, c)).min_by(|&a, &b| area(self.nodes[a].rect).total_cmp(&area(self.nodes[b].rect)));
        self.nodes.push(Node { role, info: Info { role: Some(role), ..Info::default() }, rect: r, seen, parent });
    }

    /// One line for each node, indented under its holder, `focus` marked (tests).
    pub fn dump(&self, focus: Option<usize>) -> String {
        let mut out = String::new();
        for (i, n) in self.nodes.iter().enumerate() {
            let mut depth = 0;
            let mut at = n.parent;
            while let Some(p) = at {
                depth += 1;
                at = self.nodes[p].parent;
            }
            let name = if n.info.name.is_empty() { &n.info.icon } else { &n.info.name };
            let r = n.rect;
            out.push_str(&format!(
                "{}{}{:?} {:?} {:.0},{:.0} {:.0}x{:.0}{}{}\n",
                if focus == Some(i) { "> " } else { "  " },
                "  ".repeat(depth),
                n.role,
                name,
                r.0,
                r.1,
                r.2,
                r.3,
                if n.info.on { " on" } else { "" },
                if n.info.disabled { " disabled" } else { "" }
            ));
        }
        out
    }
}

/// Orders blocks as they are read: cut into rows where nothing crosses, each row
/// into columns, and so on. Blocks that cannot be parted go by their top left.
fn xy_cut(mut blocks: Vec<(R, usize)>, rows: bool, out: &mut Vec<usize>) {
    if blocks.len() < 2 {
        out.extend(blocks.iter().map(|b| b.1));
        return;
    }
    let part = |blocks: &mut Vec<(R, usize)>, rows: bool| -> Vec<Vec<(R, usize)>> {
        let span = |r: R| if rows { (r.1, r.1 + r.3) } else { (r.0, r.0 + r.2) };
        blocks.sort_by(|a, b| span(a.0).0.total_cmp(&span(b.0).0));
        let mut parts: Vec<Vec<(R, usize)>> = Vec::new();
        let mut end = f32::MIN;
        for b in blocks.drain(..) {
            let (lo, hi) = span(b.0);
            // Rounded edges may touch by a pixel.
            if lo >= end - 1.5 || parts.is_empty() {
                parts.push(Vec::new());
            }
            end = end.max(hi);
            parts.last_mut().expect("a part").push(b);
        }
        parts
    };
    for way in [rows, !rows] {
        let mut parts = part(&mut blocks, way);
        if parts.len() > 1 {
            for p in parts {
                xy_cut(p, !way, out);
            }
            return;
        }
        blocks = parts.pop().unwrap_or_default();
    }
    blocks.sort_by(|a, b| (a.0 .1).total_cmp(&b.0 .1).then((a.0 .0).total_cmp(&b.0 .0)));
    out.extend(blocks.iter().map(|b| b.1));
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn node(role: Role, name: &str, rect: R) -> Node {
        Node { role, info: Info::new(role, name), rect, seen: rect, parent: None }
    }

    pub(crate) fn tree(nodes: Vec<Node>) -> Tree {
        Tree::from_nodes(nodes)
    }

    fn names(t: &Tree) -> Vec<String> {
        t.order().into_iter().map(|i| t.nodes[i].info.name.clone()).collect()
    }

    #[test]
    fn a_window_is_read_by_rows_and_panes() {
        // Painted in another order: a toolbar, a list at the left, an article at the right.
        let t = tree(vec![
            node(Role::Button, "reply", (300.0, 60.0, 60.0, 30.0)),
            node(Role::Row, "one", (0.0, 50.0, 200.0, 40.0)),
            node(Role::Row, "two", (0.0, 90.0, 200.0, 40.0)),
            node(Role::Scroll, "", (0.0, 50.0, 200.0, 500.0)),
            node(Role::Button, "delete", (370.0, 60.0, 60.0, 30.0)),
            node(Role::Button, "new", (10.0, 5.0, 30.0, 30.0)),
            node(Role::Field, "search", (300.0, 5.0, 200.0, 30.0)),
        ]);
        assert_eq!(names(&t), ["new", "search", "one", "two", "reply", "delete"]);
    }

    #[test]
    fn a_dialog_keeps_the_keyboard() {
        let mut nodes = vec![
            node(Role::Button, "new", (10.0, 5.0, 30.0, 30.0)),
            node(Role::Dialog, "", (100.0, 100.0, 300.0, 200.0)),
            node(Role::Button, "cancel", (200.0, 260.0, 80.0, 30.0)),
            node(Role::Button, "ok", (300.0, 260.0, 80.0, 30.0)),
        ];
        assert_eq!(names(&tree(nodes.clone())), ["cancel", "ok"]);
        // A menu opened from the dialog, partly outside it.
        nodes.push(node(Role::Menu, "", (300.0, 280.0, 150.0, 100.0)));
        nodes.push(node(Role::MenuItem, "a", (306.0, 286.0, 138.0, 32.0)));
        nodes.push(node(Role::MenuItem, "b", (306.0, 318.0, 138.0, 32.0)));
        assert_eq!(names(&tree(nodes)), ["a", "b"]);
    }

    #[test]
    fn a_card_hides_what_is_under_it() {
        let t = tree(vec![
            node(Role::Button, "under", (110.0, 110.0, 30.0, 30.0)),
            node(Role::Button, "beside", (10.0, 110.0, 30.0, 30.0)),
            node(Role::Group, "", (100.0, 100.0, 300.0, 200.0)),
            node(Role::Button, "over", (120.0, 120.0, 30.0, 30.0)),
        ]);
        assert_eq!(names(&t), ["beside", "over"]);
    }

    #[test]
    fn a_text_names_the_smallest_control_it_is_in() {
        let mut t = Tree::from_nodes(vec![node(Role::Row, "", (0.0, 0.0, 200.0, 40.0)), node(Role::Button, "", (160.0, 5.0, 30.0, 30.0)), node(Role::Button, "Given", (0.0, 50.0, 80.0, 30.0))]);
        t.words = [((10.0, 20.0), "Milk".into()), ((60.0, 20.0), "2 l".into()), ((165.0, 20.0), "x".into()), ((10.0, 60.0), "Painted".into())].into_iter().map(|(at, s)| Word { at, s }).collect();
        t.name();
        let names: Vec<&str> = t.nodes.iter().map(|n| n.info.name.as_str()).collect();
        assert_eq!(names, ["Milk 2 l", "x", "Given"]);
    }

    #[test]
    fn what_a_dialog_covers_holds_nothing_of_it() {
        // A list whose bar comes after its rows, and a dialog over it.
        let t = tree(vec![
            node(Role::Row, "under", (0.0, 100.0, 200.0, 40.0)),
            node(Role::Scroll, "", (0.0, 80.0, 200.0, 500.0)),
            node(Role::Dialog, "", (50.0, 90.0, 600.0, 400.0)),
            node(Role::Button, "up", (60.0, 120.0, 30.0, 30.0)),
        ]);
        assert_eq!((t.nodes[0].parent, t.nodes[3].parent), (Some(1), Some(2)));
        assert_eq!(names(&t), ["up"]);
    }

    #[test]
    fn a_switch_is_named_by_the_label_beside_it() {
        let mut t = Tree::from_nodes(vec![node(Role::Switch, "", (300.0, 10.0, 44.0, 26.0)), node(Role::Button, "Other", (0.0, 60.0, 80.0, 30.0))]);
        t.words = [((10.0, 16.0), "Night light".into()), ((10.0, 34.0), "Warmer colours after sunset".into()), ((10.0, 75.0), "Other".into())].into_iter().map(|(at, s)| Word { at, s }).collect();
        t.name();
        assert_eq!(t.nodes[0].info.name, "Night light");
    }

    #[test]
    fn a_row_is_pressed_beside_its_button() {
        let t = tree(vec![node(Role::Row, "row", (0.0, 0.0, 200.0, 40.0)), node(Role::Button, "in the middle", (80.0, 5.0, 40.0, 30.0))]);
        let p = t.press_at(0);
        assert!(!holds_point(t.nodes[1].rect, p) && holds_point(t.nodes[0].rect, p), "{p:?}");
    }

    #[test]
    fn hit_lists_add_only_what_is_missing() {
        let mut t = tree(vec![node(Role::Button, "b", (10.0, 10.0, 30.0, 30.0))]);
        let win = (800.0, 600.0);
        t.target((8.0, 9.0, 34.0, 32.0), Role::Item, (0.0, 0.0, win.0, win.1), win); // the same button
        t.target((0.0, 0.0, 800.0, 600.0), Role::Item, (0.0, 0.0, win.0, win.1), win); // the page
        t.target((0.0, 0.0, 100.0, 100.0), Role::Item, (0.0, 0.0, win.0, win.1), win); // holds the button
        t.target((200.0, 10.0, 60.0, 30.0), Role::Item, (0.0, 0.0, win.0, win.1), win);
        assert_eq!(t.nodes.len(), 2);
        assert_eq!(t.nodes[1].rect.0, 200.0);
    }

    #[test]
    fn arrows_stay_in_a_strip_and_in_a_column() {
        let mut nodes: Vec<Node> = (0..3).map(|i| node(Role::Choice, "c", (i as f32 * 50.0, 0.0, 50.0, 30.0))).collect();
        nodes.extend((0..2).map(|i| node(Role::Choice, "d", (i as f32 * 50.0, 60.0, 50.0, 30.0))));
        nodes.extend((0..4).map(|i| node(Role::Item, "i", (0.0, 100.0 + i as f32 * 20.0, 300.0, 20.0))));
        nodes.push(node(Role::Item, "alone", (0.0, 300.0, 20.0, 20.0)));
        let t = tree(nodes);
        let o = t.order();
        assert_eq!(t.group(&o, 1), [0, 1, 2]);
        assert_eq!(t.group(&o, 6).len(), 4);
        assert_eq!(t.group(&o, 9), [9]);
    }
}
