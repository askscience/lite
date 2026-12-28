//! Using an app with the keyboard alone: Tab and Shift+Tab (or F6) go from control
//! to control, Enter and Space press, the arrows move in a list, a menu, a strip of
//! tabs and on a slider. A ring shows where the keyboard is, only once it was used
//! for this, and goes at the first press of the mouse.
//!
//! Apps do nothing for it. The runtime works on the tree of what is painted
//! ([`crate::access`]) and answers with the pointer events a press there would have
//! made, so what a click does and what Enter does cannot differ. Until the first Tab
//! no tree exists and nothing here runs.
//!
//! An app that has a use for one of these keys (a tab in a text, a terminal) keeps
//! it with [`App::own_key`].

use std::collections::VecDeque;

use crate::access::{self, Info, Node, Role, Tree};
use crate::app::{App, Id, Pointer, Runtime, BTN_LEFT, BTN_RIGHT};
use crate::canvas::Canvas;
use crate::chrome;
use crate::geom::{inflate, inside, overlaps, union, R};
use crate::keys::{code, Key};
use crate::theme;

/// What the runtime does for the keyboard once a surface is painted.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Press { x: f32, y: f32, button: u32 },
    Scroll { x: f32, y: f32, dy: f32 },
    /// A key that was not for moving after all: the app's.
    Key(Key),
}

/// The keyboard's place on one surface.
#[derive(Default)]
pub(crate) struct Nav {
    /// The surface it moves on; `None`: not in use.
    on: Option<Id>,
    tree: Tree,
    order: Vec<usize>,
    focus: Option<usize>,
    /// The control the keyboard is on as it was when last seen, to find it again.
    was: Option<Node>,
    /// Where it was before each open dialog and menu.
    back: Vec<Option<Node>>,
    modals: usize,
    /// The field the app itself gave the typing to.
    typing: Option<Node>,
    /// `tree` is what is on the surface now.
    fresh: bool,
    /// Keys that wait for a fresh tree.
    queue: VecDeque<Key>,
    acts: VecDeque<Act>,
    /// The control just reached has still to be brought into view, or pressed (a field).
    landing: u8,
    /// The scrolling asked for last, and where the part was: when it did not move,
    /// it is at its end.
    scrolled: Option<(R, f32)>,
    /// The first key was an arrow, meant for an open menu.
    for_menu: bool,
    /// The app took an arrow for a choice of its own (files in a grid): the ring waits
    /// for the next Tab and the keys are the app's.
    rest: bool,
    /// Areas to paint again, or all of the surface.
    dirty: Vec<R>,
    all: bool,
}

/// How far the ring stands off its control, and how thick it is.
const RING_GAP: f32 = 2.0;
const RING: f32 = 2.0;
/// How far an arrow moves a slider, and a page key.
const STEP: f32 = 0.05;
/// Side room of a slider's node around its track ([`crate::widgets::slider`]).
pub(crate) const SLIDER_PAD: f32 = 10.0;

fn center(r: R) -> (f32, f32) {
    (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0)
}

fn is_arrow(c: u32) -> bool {
    matches!(c, code::UP | code::DOWN | code::LEFT | code::RIGHT)
}

/// Tab, or F6 where the app keeps Tab.
fn steps(k: &Key) -> bool {
    matches!(k.code, code::TAB | code::F6) && !k.ctrl && !k.alt
}

fn presses(k: &Key) -> bool {
    !k.ctrl && !k.alt && (k.code == code::ENTER || k.ch == Some(' '))
}

fn asks_menu(k: &Key) -> bool {
    k.code == code::MENU || (k.code == code::F10 && k.shift)
}

impl Nav {
    pub fn active(&self) -> bool {
        self.on.is_some()
    }

    /// Whether `k` on surface `id` is for moving around. `own`: the app wants it.
    fn wants(&mut self, id: Id, k: &Key, own: bool) -> bool {
        if own {
            return false;
        }
        if self.on == Some(id) {
            if self.rest {
                return steps(k);
            }
            let typed = self.typing.is_some() && !self.types() && (k.text().is_some() || matches!(k.code, code::BACKSPACE | code::DELETE));
            return steps(k) || is_arrow(k.code) || presses(k) || asks_menu(k) || matches!(k.code, code::HOME | code::END) || typed;
        }
        // Asked only for a key a menu wants: Shift or a letter leaves the menu waiting.
        let for_menu = (is_arrow(k.code) || matches!(k.code, code::HOME | code::END)) && access::menu_seen();
        if !steps(k) && !for_menu {
            return false;
        }
        *self = Nav { on: Some(id), for_menu: for_menu && !steps(k), ..Nav::default() };
        true
    }

    /// Leaves the keyboard's use: the ring goes.
    pub fn stop(&mut self) -> Option<(Id, R)> {
        let id = self.on?;
        let ring = self.focus.map(|f| self.ring_area(f));
        let typing = self.typing.as_ref().map(|n| n.rect);
        *self = Nav::default();
        access::set_elsewhere(false);
        match (ring, typing) {
            (Some(a), Some(b)) => Some((id, union(a, inflate(b, 2.0)))),
            (a, b) => a.or(b).map(|r| (id, r)),
        }
    }

    /// Whether the keyboard is where the typing goes.
    fn types(&self) -> bool {
        self.focus.is_some_and(|f| self.tree.nodes[f].role.types())
    }

    fn ring_area(&self, f: usize) -> R {
        inflate(self.tree.nodes[f].rect, RING_GAP + RING + 1.0)
    }

    /// The canvas about to be painted: it gathers the tree of a surface in use.
    pub fn before(&mut self, id: Id, cv: &mut Canvas) {
        if self.on == Some(id) {
            access::begin();
            cv.ask(true);
        }
    }

    /// The surface was painted (`cv` may stand for a part of it). `controls`: the width of
    /// the window and the middle of the row its own buttons are on.
    pub fn after(&mut self, id: Id, cv: &mut Canvas, controls: Option<(f32, f32)>, targets: impl FnOnce(&mut Targets)) {
        if self.on != Some(id) {
            return;
        }
        cv.ask(false);
        let mut t = access::end();
        let c = cv.clip();
        let size = (cv.width() as f32, cv.height() as f32);
        if c.0 <= 0.0 && c.1 <= 0.0 && c.2 >= size.0 - 0.5 && c.3 >= size.1 - 0.5 {
            targets(&mut Targets { tree: &mut t, size });
            t.name();
            self.seen(t, controls);
        } else {
            // Its names do not matter: the controls are known by their place.
            self.seen_part(t);
        }
        self.paint_ring(cv);
    }

    /// A part was painted: the tree holds unless something on it is new.
    fn seen_part(&mut self, t: Tree) {
        if !self.fresh {
            self.all = true;
            return;
        }
        for n in t.nodes.iter().filter(|n| !n.role.holds()) {
            let near = |a: R, b: R| (a.0 - b.0).abs() < 1.0 && (a.1 - b.1).abs() < 1.0 && (a.2 - b.2).abs() < 1.0 && (a.3 - b.3).abs() < 1.0;
            match self.tree.nodes.iter_mut().find(|o| o.role == n.role && near(o.rect, n.rect)) {
                Some(o) if o.info.on != n.info.on && n.role.types() => {
                    self.fresh = false;
                    self.all = true;
                    return;
                }
                Some(o) => {
                    o.info.on = n.info.on;
                    o.info.value = n.info.value;
                    o.info.disabled = n.info.disabled;
                }
                None => {
                    self.fresh = false;
                    self.all = true;
                    return;
                }
            }
        }
    }

    /// All of the surface was painted: `t` is what is on it.
    fn seen(&mut self, mut t: Tree, controls: Option<(f32, f32)>) {
        let modal = t.modal();
        let mut order = t.order();
        if let (Some((w, cy)), None) = (controls, modal) {
            // The window's own controls come last, as they are the least wanted.
            for &c in chrome::Control::here() {
                let rect = chrome::rect(c, w, cy);
                let icon = if c == chrome::Control::Close { "ui/close" } else { "ui/expand" };
                order.push(t.nodes.len());
                t.nodes.push(Node { role: Role::Button, info: Info::button("").icon(icon), rect, seen: rect, parent: None });
            }
        }
        if self.for_menu && !modal.is_some_and(|m| t.nodes[m].role == Role::Menu) {
            // No menu there: the keys are the app's.
            self.acts.extend(self.queue.drain(..).map(Act::Key));
            self.on = None;
            return;
        }
        let for_menu = std::mem::take(&mut self.for_menu);
        let modals = t.nodes.iter().filter(|n| matches!(n.role, Role::Dialog | Role::Menu)).count();
        let typing = order.iter().map(|&i| &t.nodes[i]).find(|n| n.role.types() && n.info.on).cloned();
        let first_look = self.tree.nodes.is_empty();
        self.tree = t;
        self.order = order;
        self.fresh = true;
        // Dialogs and menus that opened or closed since.
        let opened = modals > self.modals && !first_look;
        if modals > self.modals {
            self.back.resize(modals, None);
            if !first_look {
                self.back[self.modals] = self.was.take();
            }
        } else if modals < self.modals {
            self.was = self.back.drain(modals..).next().flatten().or(self.was.take());
        }
        self.modals = modals;
        // The app moved the typing (a shortcut to the search field): follow it.
        let moved = match (&typing, &self.typing) {
            (Some(a), Some(b)) => !overlaps(a.rect, b.rect) && a.info.name != b.info.name,
            (Some(_), None) => true,
            _ => false,
        };
        self.typing = typing;
        self.focus = if moved {
            self.typing.as_ref().and_then(|n| self.find(n))
        } else {
            self.was.as_ref().and_then(|n| self.find(n))
        };
        if opened && self.focus.is_none() {
            self.focus = self.first_of_modal();
        }
        if for_menu {
            // The first arrow in a menu the mouse opened: from its choice, else onto its
            // first entry (its last, going up).
            let chosen = self.order.iter().copied().find(|&i| self.tree.nodes[i].info.on);
            self.focus = chosen;
            if chosen.is_none() {
                let k = self.queue.pop_front();
                let up = k.is_some_and(|k| matches!(k.code, code::UP | code::END));
                if let Some(to) = if up { self.order.last() } else { self.order.first() }.copied() {
                    self.go(to);
                }
            }
        }
        self.keep();
        let moving = self.focus.and_then(|f| self.scroller(f)).is_some_and(|s| self.tree.nodes[s].info.moving);
        if moving && (self.landing > 0 || !self.queue.is_empty()) {
            // The list still glides: look again when it rests.
            self.fresh = false;
            self.all = true;
            return;
        }
        if self.landing > 0 {
            self.land_more();
        }
        while self.acts.is_empty() {
            let Some(k) = self.queue.pop_front() else { break };
            if !self.key(k) {
                self.acts.push_back(Act::Key(k));
            }
        }
    }

    /// Where the keyboard goes in a dialog or a menu that opened.
    fn first_of_modal(&self) -> Option<usize> {
        // A question: its last button, the answer Enter gives there.
        if self.order.len() < 4 && self.order.iter().all(|&i| self.tree.nodes[i].role == Role::Button) {
            return self.order.last().copied();
        }
        let of = |f: &dyn Fn(&Node) -> bool| self.order.iter().copied().find(|&i| f(&self.tree.nodes[i]));
        of(&|n| n.role.types() && n.info.on).or_else(|| of(&|n| n.role == Role::MenuItem && n.info.on)).or_else(|| of(&|n| n.role == Role::MenuItem)).or_else(|| of(&|n| n.role.types())).or_else(|| of(&|n| n.info.icon != "ui/close")).or_else(|| of(&|_| true))
    }

    /// The control `n` was, on the tree there is now: the same kind and name nearest
    /// to where it was, else what is nearest.
    fn find(&self, n: &Node) -> Option<usize> {
        let c = center(n.rect);
        let far = |i: usize| {
            let o = &self.tree.nodes[i];
            let p = center(o.rect);
            let mut d = (p.0 - c.0).abs() + (p.1 - c.1).abs();
            if o.role != n.role {
                d += 2000.0;
            }
            if o.info.name != n.info.name || o.info.icon != n.info.icon {
                // A name may be the state itself (Play, Pause): the place then counts.
                d += if d < 3.0 { 0.0 } else { 600.0 };
            }
            d
        };
        self.order.iter().copied().min_by(|&a, &b| far(a).total_cmp(&far(b)))
    }

    /// Remembers the control the keyboard is on.
    fn keep(&mut self) {
        self.was = self.focus.map(|f| self.tree.nodes[f].clone());
        let elsewhere = self.focus.is_some() && !self.types() && !self.rest;
        if access::set_elsewhere(elsewhere) != elsewhere {
            if let Some(t) = &self.typing {
                self.dirty.push(inflate(t.rect, 2.0));
            }
        }
    }

    /// The part that scrolls around `i`, when it can move: a list, a long menu.
    fn scroller(&self, i: usize) -> Option<usize> {
        let mut at = self.tree.nodes[i].parent;
        while let Some(p) = at {
            let n = &self.tree.nodes[p];
            if matches!(n.role, Role::Scroll | Role::Menu) && n.info.max > 0.5 {
                return Some(p);
            }
            at = n.parent;
        }
        None
    }

    /// Asks for `dy` more of part `s`; false when it is at its end.
    fn scroll(&mut self, s: usize, dy: f32) -> bool {
        if dy.abs() < 0.5 {
            return false;
        }
        let n = &self.tree.nodes[s];
        let (v, max) = (n.info.value, n.info.max);
        let end = if dy > 0.0 { v >= max - 0.5 } else { v <= 0.5 };
        let stuck = self.scrolled.is_some_and(|(r, at)| r == n.rect && at == v);
        if end || stuck {
            self.scrolled = None;
            return false;
        }
        self.scrolled = Some((n.rect, v));
        let (x, y) = center(n.seen);
        self.acts.push_back(Act::Scroll { x, y, dy });
        self.fresh = false;
        self.all = true;
        true
    }

    /// Moves the keyboard to control `i`.
    fn go(&mut self, i: usize) {
        if let Some(f) = self.focus {
            self.dirty.push(self.ring_area(f));
        }
        self.focus = Some(i);
        self.dirty.push(self.ring_area(i));
        self.keep();
        self.scrolled = None;
        self.landing = 6;
        self.land_more();
    }

    /// A held arrow presses faster than a list glides: how much further part `s`, of rows
    /// `h` tall, goes in one glide for the presses that wait. The row the keyboard is on
    /// still shows after it.
    fn waiting(&self, s: usize, h: f32, down: bool) -> f32 {
        let to = if down { code::DOWN } else { code::UP };
        let n = self.queue.iter().take_while(|q| q.code == to).count() as f32;
        let room = (self.tree.nodes[s].rect.3 / h.max(1.0)).floor() - 2.0;
        h * n.min(room.max(0.0))
    }

    /// Brings the control into view; a field is pressed, for the typing.
    fn land_more(&mut self) {
        let Some(f) = self.focus else {
            self.landing = 0;
            return;
        };
        let n = &self.tree.nodes[f];
        let (above, below) = (n.seen.1 - n.rect.1, n.rect.1 + n.rect.3 - n.seen.1 - n.seen.3);
        self.landing -= 1;
        if self.landing > 0 && n.role != Role::MenuItem && (above > 1.0 || below > 1.0) && n.rect.3 < 400.0 {
            if let Some(s) = self.scroller(f) {
                let more = self.waiting(s, n.rect.3, below > 1.0);
                let dy = if below > 1.0 { below + 10.0 + more } else { -above - 10.0 - more };
                if self.scroll(s, dy) {
                    return;
                }
            }
        }
        self.landing = 0;
        let n = &self.tree.nodes[f];
        if n.role.types() && !n.info.on {
            let (x, y) = self.tree.press_at(f);
            self.press(x, y, BTN_LEFT);
        }
    }

    fn press(&mut self, x: f32, y: f32, button: u32) {
        self.acts.push_back(Act::Press { x, y, button });
        self.fresh = false;
        self.all = true;
    }

    /// The row a control belongs to, when it is one inside a row (its delete button).
    fn host(&self, i: usize) -> Option<usize> {
        let r = self.tree.nodes[i].rect;
        let c = center(r);
        self.order.iter().copied().find(|&o| o != i && matches!(self.tree.nodes[o].role, Role::Row | Role::Item) && inside(self.tree.nodes[o].rect, c.0, c.1) && self.tree.nodes[o].rect.2 * self.tree.nodes[o].rect.3 > r.2 * r.3)
    }

    /// The next stop after the keyboard's place (or before it): a list or a strip is
    /// one stop, at its chosen entry, and the buttons in a row follow that row.
    fn next(&self, back: bool) -> Option<usize> {
        let n = self.order.len();
        if n == 0 {
            return None;
        }
        let Some(f) = self.focus else { return self.enter(self.order[if back { n - 1 } else { 0 }], back) };
        let at = self.order.iter().position(|&o| o == f)?;
        let home = self.host(f).unwrap_or(f);
        let mates = self.tree.group(&self.order, home);
        for step in 1..=n {
            let c = self.order[if back { (at + n - step) % n } else { (at + step) % n }];
            match self.host(c) {
                Some(h) if h == home => return Some(c),
                Some(h) if self.tree.group(&self.order, h).len() > 1 => continue,
                _ => {}
            }
            // From a button in a row back to the row itself.
            if c == home {
                return Some(c);
            }
            if mates.len() > 1 && mates.contains(&c) {
                continue;
            }
            return self.enter(c, back);
        }
        Some(f)
    }

    /// The entry of `c`'s list or strip the keyboard enters at.
    fn enter(&self, c: usize, _back: bool) -> Option<usize> {
        let g = self.tree.group(&self.order, c);
        if g.len() < 2 {
            return Some(c);
        }
        g.iter().copied().find(|&i| self.tree.nodes[i].info.on).or(g.first().copied())
    }

    /// Handles a key on the fresh tree; false when it is the app's.
    fn key(&mut self, k: Key) -> bool {
        if steps(&k) {
            return self.step(k);
        }
        let Some(f) = self.focus else { return false };
        let role = self.tree.nodes[f].role;
        if asks_menu(&k) {
            let (x, y) = self.tree.press_at(f);
            self.press(x, y, BTN_RIGHT);
            return true;
        }
        if role.types() || role == Role::Area {
            return false;
        }
        if presses(&k) {
            if role != Role::Slider {
                let (x, y) = self.tree.press_at(f);
                self.press(x, y, BTN_LEFT);
            }
            return true;
        }
        if is_arrow(k.code) || matches!(k.code, code::HOME | code::END) {
            if !k.ctrl && !k.alt && self.arrow(f, role, k) {
                return true;
            }
            if self.tree.modal().is_some() {
                // Between a dialog's buttons.
                if let Some(to) = self.next(matches!(k.code, code::UP | code::LEFT)).filter(|_| is_arrow(k.code)) {
                    self.go(to);
                }
                return true;
            }
            if self.typing.is_some() {
                // It would move the cursor of a field the keyboard has left.
                return true;
            }
            self.rest = true;
            self.dirty.push(self.ring_area(f));
            self.keep();
            return false;
        }
        // Typing meant for nobody: the field that has it does not show it. A menu to
        // search in goes on filtering.
        role != Role::MenuItem
    }

    fn step(&mut self, k: Key) -> bool {
        self.rest = false;
        let Some(to) = self.next(k.shift) else {
            if self.tree.modal().is_some() {
                // Nothing to go to in what is open: the keyboard stays there.
                return true;
            }
            self.on = None;
            return false;
        };
        // More controls of a page wait below: show them before leaving it.
        if let Some(f) = self.focus {
            let home = self.host(f).unwrap_or(f);
            let mates = self.tree.group(&self.order, home);
            // Tab leaves a long list, and does not go to its end. A list on a page, with
            // other controls around it, does not end the page.
            let page = |s: usize| {
                let n = &self.tree.nodes[s];
                let left = if k.shift { n.info.value } else { n.info.max - n.info.value };
                mates.len() < 2 || left < n.rect.3 * 8.0 && self.order.iter().any(|&o| self.tree.scroll_of(o) == Some(s) && !mates.contains(&o) && self.host(o).is_none())
            };
            if let Some(s) = self.tree.scroll_of(f).filter(|&s| page(s)) {
                let leaves = {
                    let r = self.tree.nodes[s].rect;
                    let c = center(self.tree.nodes[to].seen);
                    let (a, b) = (self.order.iter().position(|&o| o == f), self.order.iter().position(|&o| o == to));
                    !inside(r, c.0, c.1) || self.tree.scroll_of(to) != Some(s) || (if k.shift { b >= a } else { b <= a })
                };
                let dy = self.tree.nodes[s].rect.3 * 0.5;
                if leaves && self.tree.nodes[s].info.max > 0.5 && self.scroll(s, if k.shift { -dy } else { dy }) {
                    self.queue.push_front(k);
                    return true;
                }
            }
        }
        self.go(to);
        true
    }

    fn arrow(&mut self, f: usize, role: Role, k: Key) -> bool {
        let fwd = matches!(k.code, code::DOWN | code::RIGHT);
        match role {
            Role::Slider => {
                let n = &self.tree.nodes[f];
                let v = match k.code {
                    code::HOME => 0.0,
                    code::END => 1.0,
                    code::UP | code::RIGHT => n.info.value + STEP,
                    _ => n.info.value - STEP,
                };
                let r = n.rect;
                let v = v.clamp(0.0, 1.0);
                // A fader stands upright.
                let (x, y) = if r.3 > r.2 {
                    (r.0 + r.2 / 2.0, r.1 + r.3 - SLIDER_PAD - (r.3 - 2.0 * SLIDER_PAD) * v)
                } else {
                    (r.0 + SLIDER_PAD + (r.2 - 2.0 * SLIDER_PAD) * v, r.1 + r.3 / 2.0)
                };
                self.press(x, y, BTN_LEFT);
                return true;
            }
            Role::Select => {
                if matches!(k.code, code::UP | code::DOWN) {
                    let (x, y) = self.tree.press_at(f);
                    self.press(x, y, BTN_LEFT);
                }
                return true;
            }
            _ => {}
        }
        let home = self.host(f).unwrap_or(f);
        let g = self.tree.group(&self.order, home);
        if g.len() < 2 && !(role == Role::MenuItem || self.tree.nodes[home].role == Role::Row) {
            return false;
        }
        let at = g.iter().position(|&i| i == home).unwrap_or(0);
        if role == Role::Choice {
            let to = match k.code {
                code::HOME => 0,
                code::END => g.len() - 1,
                _ if fwd => (at + 1) % g.len(),
                _ => (at + g.len() - 1) % g.len(),
            };
            self.go(g[to]);
            // Choosing is what the arrows do on a strip.
            let (x, y) = self.tree.press_at(g[to]);
            self.press(x, y, BTN_LEFT);
            return true;
        }
        if matches!(k.code, code::HOME | code::END) {
            let end = k.code == code::END;
            if let Some(s) = self.scroller(home) {
                let i = &self.tree.nodes[s].info;
                let dy = if end { i.max - i.value } else { -i.value };
                if self.scroll(s, dy) {
                    self.queue.push_front(k);
                    return true;
                }
            }
            self.go(if end { g[g.len() - 1] } else { g[0] });
            return true;
        }
        let c = center(self.tree.nodes[home].rect);
        let to = g.iter().copied().filter(|&i| i != home).filter_map(|i| {
            let p = center(self.tree.nodes[i].rect);
            let (along, across) = match k.code {
                code::DOWN => (p.1 - c.1, p.0 - c.0),
                code::UP => (c.1 - p.1, p.0 - c.0),
                code::RIGHT => (p.0 - c.0, p.1 - c.1),
                _ => (c.0 - p.0, p.1 - c.1),
            };
            // Left and right stay on their line.
            let ok = along > 2.0 && (matches!(k.code, code::UP | code::DOWN) || across.abs() < self.tree.nodes[home].rect.3 / 2.0);
            ok.then_some((i, along, across.abs()))
        });
        let to = to.min_by(|a, b| a.1.round().total_cmp(&b.1.round()).then(a.2.total_cmp(&b.2))).map(|t| t.0);
        if let Some(to) = to {
            self.go(to);
            return true;
        }
        if matches!(k.code, code::LEFT | code::RIGHT) {
            // On a grid the line before or after; nothing to the side of a plain list.
            let grid = g.iter().any(|&i| (self.tree.nodes[i].rect.0 - self.tree.nodes[home].rect.0).abs() > 2.0);
            let to = if fwd { g.get(at + 1) } else { at.checked_sub(1).and_then(|i| g.get(i)) };
            return match to {
                Some(&to) if grid => {
                    self.go(to);
                    true
                }
                _ => grid,
            };
        }
        // The end of what shows: more of the list, or around a menu.
        if let Some(s) = self.scroller(home) {
            let h = self.tree.nodes[home].rect.3;
            let dy = h * 1.5 + self.waiting(s, h, fwd);
            if self.scroll(s, if fwd { dy } else { -dy }) {
                self.queue.push_front(k);
                return true;
            }
        }
        if role == Role::MenuItem && self.scroller(home).is_none() {
            self.go(if fwd { g[0] } else { g[g.len() - 1] });
        }
        true
    }

    /// The ring around the control the keyboard is on.
    fn paint_ring(&self, cv: &mut Canvas) {
        let Some(f) = self.focus.filter(|_| !self.rest) else { return };
        let n = &self.tree.nodes[f];
        let a = self.ring_area(f);
        if !cv.visible(a.0, a.1, a.2, a.3) {
            return;
        }
        let th = theme::current();
        // Inside the surface, also for a control at its edge.
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        let r = inflate(n.rect, RING_GAP);
        let (x0, y0) = (r.0.max(RING), r.1.max(RING));
        let (x1, y1) = ((r.0 + r.2).min(w - RING), (r.1 + r.3).min(h - RING));
        let r = (x0, y0, x1 - x0, y1 - y0);
        let round = (n.rect.2 - n.rect.3).abs() < 1.0 && n.rect.3 <= 48.0 && n.role == Role::Button;
        let radius = if round { r.3 / 2.0 } else { (th.num("style.control_radius") + RING_GAP).min(r.3 / 2.0) };
        let color = th.color("control.field_focus");
        let out = inflate(r, RING);
        let draw = |cv: &mut Canvas| crate::canvas::fill_ring(cv, (out.0, out.1, out.2, out.3, radius + RING), (r.0, r.1, r.2, r.3, radius), color);
        // A row half under the edge of its list has its ring cut there too.
        match self.tree.scroll_of(f).map(|s| inflate(self.tree.nodes[s].rect, RING_GAP + RING)) {
            Some(v) if n.seen != n.rect => crate::canvas::clipped(cv, v, draw),
            _ => draw(cv),
        }
    }
}

/// Where an app tells of what it painted by itself ([`App::targets`]).
pub struct Targets<'a> {
    pub(crate) tree: &'a mut Tree,
    pub(crate) size: (f32, f32),
}

impl Targets<'_> {
    /// The clickable areas of the hit list the app keeps. Those lite-ui's controls
    /// told of already are left out, and what lies behind an open dialog.
    pub fn hits<H>(&mut self, hits: &[(R, H)]) {
        self.hits_as(Role::Item, hits);
    }

    /// The same for areas that all are `role` (the rows of a list).
    pub fn hits_as<H>(&mut self, role: Role, hits: &[(R, H)]) {
        self.hits_in((0.0, 0.0, self.size.0, self.size.1), role, hits);
    }

    /// The same for areas that scroll in `view`.
    pub fn hits_in<H>(&mut self, view: R, role: Role, hits: &[(R, H)]) {
        let mut from = 0;
        if let Some(m) = self.tree.modal() {
            let card = self.tree.nodes[m].rect;
            let whole = |r: R| r.2 >= self.size.0 - 2.0 && r.3 >= self.size.1 - 60.0;
            let near = |r: R| (r.0 - card.0).abs() < 3.0 && (r.1 - card.1).abs() < 3.0 && (r.2 - card.2).abs() < 6.0 && (r.3 - card.3).abs() < 6.0;
            match hits.iter().rposition(|(r, _)| near(*r) || whole(*r)) {
                Some(i) => from = i + 1,
                None => return,
            }
        }
        for (r, _) in &hits[from..] {
            self.tree.target(*r, role, view, self.size);
        }
    }

    /// One control.
    pub fn one(&mut self, r: R, role: Role) {
        self.tree.target(r, role, (0.0, 0.0, self.size.0, self.size.1), self.size);
    }

    /// A part with keys of its own (a sheet's cells, a map): the keyboard stops on it
    /// and the keys go to the app.
    pub fn area(&mut self, r: R, name: &str) {
        self.tree.nodes.push(Node { role: Role::Area, info: Info::new(Role::Area, name), rect: r, seen: r, parent: None });
    }
}

impl<A: App> Runtime<A> {
    /// Whether key `k` moved the keyboard's place or pressed something: the app does
    /// not get it then.
    pub(crate) fn nav_key(&mut self, k: Key) -> bool {
        let Some(id) = self.cx.keyboard_on else { return false };
        let nav = &mut self.cx.nav;
        if nav.on != Some(id) && !steps(&k) && !is_arrow(k.code) && !matches!(k.code, code::HOME | code::END) {
            return false;
        }
        // On a control the keys are for moving, whatever the app does with them in its text.
        let on_control = nav.on == Some(id) && !nav.rest && nav.focus.is_some_and(|f| !nav.tree.nodes[f].role.types() && nav.tree.nodes[f].role != Role::Area);
        let own = !on_control && self.app.as_ref().is_some_and(|a| a.own_key(id, &k));
        let nav = &mut self.cx.nav;
        if !nav.wants(id, &k, own) {
            return false;
        }
        if nav.fresh && nav.queue.is_empty() && nav.acts.is_empty() {
            if !nav.key(k) {
                return false;
            }
        } else {
            nav.queue.push_back(k);
            nav.all = true;
        }
        self.nav_turn();
        true
    }

    /// Does what the keyboard asked for. True when there is something to paint.
    pub(crate) fn nav_turn(&mut self) -> bool {
        let nav = &mut self.cx.nav;
        let id = nav.on;
        if nav.acts.is_empty() && nav.dirty.is_empty() && !nav.all {
            return false;
        }
        let dirty = std::mem::take(&mut nav.dirty);
        let all = std::mem::take(&mut nav.all);
        let acts = std::mem::take(&mut nav.acts);
        if crate::app::tracing_input() {
            crate::app::trace_input(format_args!("keyboard {acts:?} at\n{}", nav.tree.dump(nav.focus)));
        }
        let Some(id) = id.or(self.cx.keyboard_on) else { return false };
        for a in acts {
            match a {
                Act::Key(k) => {
                    self.with(|app, cx| app.key(cx, k));
                }
                Act::Press { x, y, button } => {
                    self.nav_pointer(id, x, y, &[Pointer::Press { button, x, y }, Pointer::Release { button, x, y }]);
                }
                Act::Scroll { x, y, dy } => self.nav_pointer(id, x, y, &[Pointer::Scroll { dy }]),
            }
        }
        if all {
            self.cx.mark(id);
        }
        for r in dirty {
            self.cx.mark_area(id, r);
        }
        true
    }

    /// Hands the app `events` at (`x`, `y`) of surface `id` as if the pointer was
    /// there, and puts the pointer back.
    fn nav_pointer(&mut self, id: Id, x: f32, y: f32, events: &[Pointer]) {
        let was = self.cx.pointer();
        self.cx.put_pointer(Some((id, x, y)));
        for ev in std::iter::once(&Pointer::Motion { x, y }).chain(events) {
            self.cx.stage_pointer(id, *ev);
            if !self.cx.exists(id) {
                break;
            }
            if !self.window_controls(id, *ev) {
                self.with(|app, cx| app.pointer(cx, id, *ev));
            }
        }
        self.cx.menu_changed();
        self.cx.drop_move();
        self.cx.put_pointer(was);
        if self.cx.exists(id) {
            let ev = match was {
                // On the window's edge the app has no pointer ([`crate::edges`]).
                Some((on, x, y)) if on == id && self.cx.edges.over.is_none() => Pointer::Motion { x, y },
                _ => Pointer::Leave,
            };
            if !self.window_controls(id, ev) {
                self.with(|app, cx| app.pointer(cx, id, ev));
            }
        }
    }

    /// A real press or another surface with the keyboard: the ring goes.
    pub(crate) fn nav_stop(&mut self) {
        if let Some((id, r)) = self.cx.nav.stop() {
            self.cx.mark_area(id, r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::tests::{node, tree};

    fn key(code: u32) -> Key {
        Key { code, ch: None, letter: None, ctrl: false, shift: false, alt: false }
    }

    fn back_tab() -> Key {
        Key { shift: true, ..key(code::TAB) }
    }

    const SPACE: Key = Key { code: 0, ch: Some(' '), letter: Some(' '), ctrl: false, shift: false, alt: false };

    /// A nav on surface 0 that has seen `t`.
    fn on(t: Tree) -> Nav {
        let mut n = Nav { on: Some(0), ..Nav::default() };
        n.seen(t, None);
        n
    }

    fn name(n: &Nav) -> String {
        n.focus.map(|f| n.tree.nodes[f].info.name.clone()).unwrap_or_default()
    }

    fn page() -> Vec<Node> {
        let mut v = vec![node(Role::Button, "new", (10.0, 5.0, 30.0, 30.0)), node(Role::Button, "more", (50.0, 5.0, 30.0, 30.0))];
        for i in 0..4 {
            v.push(node(Role::Row, &format!("row {i}"), (0.0, 50.0 + 40.0 * i as f32, 300.0, 40.0)));
            v.push(node(Role::Button, &format!("delete {i}"), (260.0, 55.0 + 40.0 * i as f32, 30.0, 30.0)));
        }
        v[4].info.on = true;
        v.push(node(Role::Button, "last", (10.0, 500.0, 80.0, 30.0)));
        v
    }

    #[test]
    fn tab_stops_once_on_a_list_at_its_chosen_row() {
        let mut n = on(tree(page()));
        let mut seen = Vec::new();
        for _ in 0..6 {
            assert!(n.key(key(code::TAB)));
            seen.push(name(&n));
        }
        assert_eq!(seen, ["new", "more", "row 1", "delete 1", "last", "new"]);
        n.key(back_tab());
        n.key(back_tab());
        assert_eq!(name(&n), "row 1");
    }

    #[test]
    fn arrows_move_in_the_list_and_enter_presses() {
        let mut n = on(tree(page()));
        for _ in 0..3 {
            n.key(key(code::TAB));
        }
        n.key(key(code::DOWN));
        assert_eq!(name(&n), "row 2");
        n.key(key(code::HOME));
        assert_eq!(name(&n), "row 0");
        n.key(key(code::UP));
        assert_eq!(name(&n), "row 0");
        assert!(n.acts.is_empty());
        n.key(key(code::ENTER));
        let Some(Act::Press { x, y, button }) = n.acts.pop_front() else { panic!("no press") };
        assert!(inside((0.0, 50.0, 260.0, 40.0), x, y) && button == BTN_LEFT);
        // On a plain button the arrows are the app's.
        let mut n = on(tree(page()));
        n.key(key(code::TAB));
        assert!(!n.key(key(code::DOWN)));
    }

    #[test]
    fn a_dialog_takes_the_keyboard_and_gives_it_back() {
        let mut n = on(tree(page()));
        n.key(key(code::TAB));
        n.key(key(code::TAB));
        let mut open = page();
        open.push(node(Role::Dialog, "", (50.0, 100.0, 300.0, 200.0)));
        open.push(node(Role::Button, "Cancel", (100.0, 250.0, 80.0, 30.0)));
        open.push(node(Role::Button, "Delete", (200.0, 250.0, 80.0, 30.0)));
        n.seen(tree(open), None);
        assert_eq!(name(&n), "Delete", "what Enter answers");
        n.key(key(code::TAB));
        n.key(key(code::TAB));
        assert_eq!(name(&n), "Delete", "Tab stays in the dialog");
        n.seen(tree(page()), None);
        assert_eq!(name(&n), "more");
    }

    #[test]
    fn an_arrow_the_app_takes_rests_the_ring() {
        let mut n = on(tree(page()));
        n.key(key(code::TAB));
        assert!(!n.key(key(code::DOWN)), "the app's");
        assert!(n.rest && !n.wants(0, &key(code::ENTER), false), "and so is Enter then");
        assert!(n.wants(0, &key(code::TAB), false) && n.key(key(code::TAB)));
        assert_eq!((n.rest, name(&n)), (false, "more".into()));
        // Between the buttons of a question the arrows move.
        let mut open = page();
        open.push(node(Role::Dialog, "", (50.0, 100.0, 300.0, 200.0)));
        open.push(node(Role::Button, "Cancel", (100.0, 250.0, 80.0, 30.0)));
        open.push(node(Role::Button, "Delete", (200.0, 250.0, 80.0, 30.0)));
        n.seen(tree(open), None);
        assert!(n.key(key(code::LEFT)));
        assert_eq!(name(&n), "Cancel");
    }

    #[test]
    fn a_held_arrow_scrolls_once_for_all_its_presses() {
        let mut v = vec![node(Role::Scroll, "", (0.0, 0.0, 300.0, 200.0))];
        v[0].info.max = 1000.0;
        for i in 0..5 {
            v.push(node(Role::Row, &format!("row {i}"), (0.0, 40.0 * i as f32, 300.0, 40.0)));
        }
        let mut n = on(tree(v));
        n.focus = Some(5);
        n.queue = VecDeque::from([key(code::DOWN), key(code::DOWN)]);
        assert!(n.key(key(code::DOWN)));
        assert!(matches!(n.acts.pop_front(), Some(Act::Scroll { dy, .. }) if dy == 140.0));
        assert_eq!(n.queue.len(), 3, "and all three move the keyboard after it");
    }

    #[test]
    fn the_first_arrow_enters_a_menu_the_mouse_opened() {
        let menu = |on: Option<usize>| {
            let mut v = vec![node(Role::Button, "more", (0.0, 0.0, 30.0, 30.0)), node(Role::Menu, "", (0.0, 40.0, 200.0, 120.0))];
            for i in 0..3 {
                let mut n = node(Role::MenuItem, &format!("item {i}"), (0.0, 40.0 + 40.0 * i as f32, 200.0, 40.0));
                n.parent = Some(1);
                n.info.on = on == Some(i);
                v.push(n);
            }
            tree(v)
        };
        for (on, code, to) in [(None, code::DOWN, "item 0"), (None, code::UP, "item 2"), (Some(1), code::DOWN, "item 2"), (Some(1), code::UP, "item 0")] {
            let mut n = Nav { on: Some(0), for_menu: true, queue: VecDeque::from([key(code)]), ..Nav::default() };
            n.seen(menu(on), None);
            assert_eq!((name(&n).as_str(), n.acts.len()), (to, 0));
            // Not on the menu's own button behind it.
            assert!(n.key(key(code::ENTER)));
            assert!(matches!(n.acts.pop_front(), Some(Act::Press { .. })));
        }
    }

    #[test]
    fn a_menu_opens_at_its_choice_and_goes_around() {
        let mut n = on(tree(page()));
        n.key(key(code::TAB));
        let mut open = page();
        open.push(node(Role::Menu, "", (50.0, 100.0, 200.0, 120.0)));
        for i in 0..3 {
            open.push(node(Role::MenuItem, &format!("item {i}"), (56.0, 106.0 + 32.0 * i as f32, 188.0, 32.0)));
        }
        let at = open.len() - 1;
        open[at].info.on = true;
        n.seen(tree(open), None);
        assert_eq!(name(&n), "item 2");
        n.key(key(code::DOWN));
        assert_eq!(name(&n), "item 0");
        n.key(key(code::UP));
        assert_eq!(name(&n), "item 2");
    }

    #[test]
    fn a_strip_chooses_with_the_arrows() {
        let mut v: Vec<Node> = (0..3).map(|i| node(Role::Choice, &format!("tab {i}"), (i as f32 * 60.0, 0.0, 60.0, 30.0))).collect();
        v[1].info.on = true;
        let mut n = on(tree(v));
        n.key(key(code::TAB));
        assert_eq!(name(&n), "tab 1");
        n.key(key(code::RIGHT));
        assert_eq!(name(&n), "tab 2");
        assert!(matches!(n.acts.pop_front(), Some(Act::Press { x, .. }) if x > 120.0));
    }

    #[test]
    fn a_field_is_pressed_on_arrival_and_keeps_its_keys() {
        let mut n = on(tree(vec![node(Role::Button, "a", (0.0, 0.0, 30.0, 30.0)), node(Role::Field, "f", (40.0, 0.0, 200.0, 30.0))]));
        n.key(key(code::TAB));
        n.key(key(code::TAB));
        assert!(matches!(n.acts.pop_front(), Some(Act::Press { .. })));
        assert!(!n.key(SPACE) && !n.key(key(code::LEFT)) && !n.key(key(code::ENTER)));
        // The app gave the typing to a field by itself: the keyboard follows.
        let mut v = vec![node(Role::Button, "a", (0.0, 0.0, 30.0, 30.0)), node(Role::Field, "f", (40.0, 0.0, 200.0, 30.0))];
        let mut n = on(tree(v.clone()));
        n.key(key(code::TAB));
        v[1].info.on = true;
        n.seen(tree(v), None);
        assert_eq!(name(&n), "f");
    }

    #[test]
    fn a_slider_moves_by_steps() {
        let mut s = node(Role::Slider, "volume", (0.0, 0.0, 120.0, 24.0));
        s.info.value = 0.5;
        let mut n = on(tree(vec![s]));
        n.key(key(code::TAB));
        n.key(key(code::RIGHT));
        assert!(matches!(n.acts.pop_front(), Some(Act::Press { x, .. }) if (x - 65.0).abs() < 0.1));
    }

    /// Rows `from`.. of a long list in a view 200 high.
    fn list(from: usize) -> Tree {
        let mut v = Vec::new();
        for i in 0..5 {
            v.push(node(Role::Row, &format!("row {}", from + i), (0.0, 40.0 * i as f32, 300.0, 40.0)));
        }
        let mut s = node(Role::Scroll, "", (0.0, 0.0, 300.0, 200.0));
        s.info.value = from as f32 * 40.0;
        s.info.max = 400.0;
        v.push(s);
        tree(v)
    }

    #[test]
    fn a_list_scrolls_under_the_arrows() {
        let mut n = on(list(0));
        n.key(key(code::TAB));
        n.key(key(code::END));
        // The end is asked for, and the key waits for it.
        assert!(matches!(n.acts.pop_front(), Some(Act::Scroll { dy, .. }) if dy == 400.0));
        n.seen(list(10), None);
        assert_eq!(name(&n), "row 14");
        n.key(key(code::DOWN));
        assert_eq!(name(&n), "row 14");
        assert!(n.acts.is_empty());
        // Up at the top row of what shows scrolls back.
        for _ in 0..4 {
            n.key(key(code::UP));
        }
        assert_eq!(name(&n), "row 10");
        n.key(key(code::UP));
        assert!(matches!(n.acts.pop_front(), Some(Act::Scroll { dy, .. }) if dy < 0.0));
        n.seen(list(9), None);
        assert_eq!(name(&n), "row 9");
    }

    #[test]
    fn a_form_shows_its_lower_part_before_the_keyboard_leaves_it() {
        let form = |off: f32| {
            let mut v = Vec::new();
            for i in 0..6 {
                let mut b = node(Role::Button, &format!("b{i}"), (0.0, 80.0 * i as f32 - off, 100.0, 30.0));
                if b.rect.1 >= 0.0 && b.rect.1 < 200.0 {
                    b.seen.3 = b.rect.3.min(200.0 - b.rect.1);
                    v.push(b);
                }
            }
            let mut s = node(Role::Scroll, "", (0.0, 0.0, 300.0, 200.0));
            (s.info.value, s.info.max) = (off, 240.0);
            v.push(s);
            v.push(node(Role::Button, "ok", (0.0, 300.0, 80.0, 30.0)));
            tree(v)
        };
        let mut n = on(form(0.0));
        let mut off: f32 = 0.0;
        let mut seen = Vec::new();
        for _ in 0..7 {
            n.key(key(code::TAB));
            for _ in 0..5 {
                let Some(Act::Scroll { dy, .. }) = n.acts.pop_front() else { break };
                off = (off + dy).clamp(0.0, 240.0);
                n.seen(form(off), None);
            }
            seen.push(name(&n));
        }
        assert_eq!(seen, ["b0", "b1", "b2", "b3", "b4", "b5", "ok"]);
    }

    #[test]
    fn a_part_painted_again_keeps_the_tree_unless_something_is_new() {
        let mut n = on(tree(page()));
        n.key(key(code::TAB));
        n.dirty.clear();
        n.seen_part(tree(vec![page()[0].clone()]));
        assert!(n.fresh && !n.all);
        n.seen_part(tree(vec![node(Role::Button, "new one", (400.0, 5.0, 30.0, 30.0))]));
        assert!(!n.fresh && n.all);
    }

    #[test]
    fn only_tab_wakes_it_and_a_press_ends_it() {
        let mut n = Nav::default();
        access::menu_seen();
        assert!(!n.wants(0, &key(code::DOWN), false));
        assert!(!n.wants(0, &key(code::TAB), true), "the app keeps its Tab");
        assert!(n.wants(0, &key(code::TAB), false) && n.active());
        n.seen(tree(page()), None);
        n.key(key(code::TAB));
        assert_eq!(n.stop().map(|s| s.0), Some(0));
        assert!(!n.active());
    }
}
