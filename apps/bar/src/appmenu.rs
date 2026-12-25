//! The focused window's menus at the left of the bar (LiteAura:
//! `hudWindowMenu.js`; `window_menu` in the settings).
//!
//! `menubar` (the default): the window's icon and name, whose menu
//! holds what belongs to the app and to the window, then a title for each menu
//! the window publishes (File, Edit, View...). A press opens a menu; with one open
//! the pointer over another title opens that one, and Left and Right go from one to
//! the next. Titles that do not fit before the clock go into a last "More" menu.
//! `single`: everything in the name's menu. `off`: nothing.
//!
//! A Lite app sends its menus through its message socket (lite-ui `chrome`): in
//! the menu bar when its window takes the focus and again when they change, for one
//! menu when it opens. Full screen and Close window go through sway, so they work
//! for every window (foot, Flatpak apps), and are all another program's window has.
//!
//! Cost: the focused window comes from sway's events on a subscribed socket
//! (no polling); a window's desktop entry is read when it first gets the
//! focus (`<app_id>.desktop` alone; all entries only when no file has that
//! name) and kept; a menu is built when it opens.

use lite_core::apps::{self, App as DesktopApp};
use lite_core::settings::WindowMenu as Mode;
use lite_core::theme::{app_icon, c, n, BAR_H};
use lite_core::tone::Borrowed;
use lite_core::{bus, sway, Settings};
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer};
use lite_ui::chrome::{self, BarMenu, MenuEntry, Title};
use lite_ui::i18n::{self, t};
use lite_ui::menu::{Click, ContextMenu, Entry, Item, Nav};
use lite_ui::{geom, inside, widgets, Canvas, Key, Text, Weight, R};

use crate::seams::{self, Seam};
use crate::tiling::Tiler;

/// Menu ids of the window rows; the app's entries are `APP + index`.
const FULLSCREEN: u32 = 1;
const CLOSE: u32 = 2;
const APP: u32 = 1000;
/// The window's icon and its widest name.
const ICON: f32 = 18.0;
const NAME_MAX: f32 = 180.0;
/// The titles' text and the space at each side of it.
const TEXT: f32 = 13.0;
const PAD: f32 = 9.0;

/// The window with the focus, as sway reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct Focus {
    pub con: i64,
    pub app_id: String,
    pub fullscreen: bool,
}

impl Focus {
    /// Whether its app answers for its menus (a plain Lite name: it names a socket).
    fn lite(&self) -> bool {
        self.app_id.starts_with("lite-") && self.app_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }
}

/// A title in the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    /// The window's name.
    Name,
    /// `menus[i]`.
    Menu(usize),
    /// The menus from `i` on, which had no room.
    More(usize),
}

struct Open {
    id: Id,
    slot: Slot,
    menu: Option<ContextMenu>,
    bounds: (f32, f32),
}

/// How many windows' desktop entries the bar keeps.
const FOUND_MAX: usize = 8;

pub struct WindowMenu {
    ipc: Option<sway::Ipc>,
    tiler: Tiler,
    mode: Mode,
    pub focus: Option<Focus>,
    /// The window out of full screen while the bar is over it: its menu still says full.
    peeking: Option<i64>,
    /// "Exit full screen" was chosen while peeking.
    leave: bool,
    /// Desktop entries found by app id (`None`: the app id has no file of its
    /// own), a few, kept for their names and rendered icons.
    found: Vec<(String, Option<DesktopApp>)>,
    /// All desktop entries, read only for an app id without a file of its own.
    apps: Option<Vec<DesktopApp>>,
    /// The app that sends its menus as they change.
    watched: Option<String>,
    /// The focused window's entries, and the menus made of them.
    own: Vec<MenuEntry>,
    menus: Vec<BarMenu>,
    /// Where the titles were drawn (none while no window has the focus).
    slots: Vec<(R, Slot)>,
    hover: Option<Slot>,
    open: Option<Open>,
    /// The tone of the window, for its menus.
    tone: Borrowed,
}

fn focus_of(w: sway::Win) -> Focus {
    Focus { con: w.id, app_id: w.app_id, fullscreen: w.fullscreen }
}

impl WindowMenu {
    pub fn new() -> WindowMenu {
        let s = Settings::load();
        let mut ipc = sway::Ipc::connect_to(r#"["window","workspace","binding"]"#);
        let focus = ipc.as_mut().and_then(|i| i.windows().into_iter().find(|w| w.focused)).map(focus_of);
        let tiler = Tiler::new(ipc.as_mut(), &s);
        let mut m = WindowMenu {
            ipc,
            tiler,
            mode: s.window_menu,
            focus,
            peeking: None,
            leave: false,
            found: Vec::new(),
            apps: None,
            watched: None,
            own: Vec::new(),
            menus: Vec::new(),
            slots: Vec::new(),
            hover: None,
            open: None,
            tone: Borrowed::default(),
        };
        m.follow(true);
        m
    }

    /// The settings changed: the tiles, and how the menus show.
    pub fn reload<A: App>(&mut self, cx: &mut Cx<A>) {
        let s = Settings::load();
        if let Some(ipc) = self.ipc.as_mut() {
            self.tiler.apply(ipc, &s);
        }
        if s.window_menu != self.mode {
            self.close(cx);
            self.mode = s.window_menu;
            self.follow(true);
        }
    }

    /// The launcher opened: a window may come. (The focused tile may have another
    /// shape since it was last looked at: sway tells nothing of a resize.)
    pub fn window_may_come(&mut self) {
        if let Some(ipc) = self.ipc.as_mut() {
            self.tiler.split(ipc);
        }
    }

    /// The screen changed: the tiles got other places.
    pub fn screen_changed(&mut self) {
        self.tiler.moved();
    }

    pub fn wake_in(&self) -> Option<std::time::Duration> {
        self.tiler.wake_in()
    }

    /// The seams between the tiles, when they may have changed.
    pub fn seams(&mut self) -> Option<Vec<Seam>> {
        self.tiler.seams(self.ipc.as_mut()?)
    }

    /// Where a seam is now.
    pub fn seam_edge(&mut self, s: &Seam) -> Option<i32> {
        seams::edge(&self.ipc.as_mut()?.tree()?, s.con, s.across)
    }

    /// Brings a seam to `to`.
    pub fn pull_seam(&mut self, s: &Seam, to: i32) {
        let Some(ipc) = self.ipc.as_mut() else { return };
        if let Some(c) = ipc.tree().and_then(|t| seams::pull(&t, s.con, s.across, to)) {
            ipc.command(&c);
        }
    }

    /// A seam was let go.
    pub fn seam_dropped(&mut self) {
        self.tiler.moved();
        self.window_may_come();
    }

    /// Asks the focused window's app for its menus, and tells the one before that
    /// they are not shown any more. `moved`: another window has the focus.
    fn follow(&mut self, moved: bool) {
        let app = self.focus.as_ref().filter(|f| self.mode == Mode::Menubar && f.lite()).map(|f| f.app_id.clone());
        if !moved {
            return;
        }
        if self.watched != app {
            if let Some(w) = self.watched.take() {
                app::send(&w, &format!("{} unwatch", chrome::MSG));
            }
            self.take(Vec::new());
        }
        self.watched = app.filter(|a| app::send(a, &format!("{} watch {}", chrome::MSG, bus::BAR)));
    }

    fn take(&mut self, own: Vec<MenuEntry>) {
        self.menus = chrome::tree(&own, APP);
        self.own = own;
    }

    /// The sway events socket, to wait on.
    pub fn fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        use std::os::fd::AsFd;
        self.ipc.as_ref().map(|i| i.events.as_fd())
    }

    /// Reads sway's events; true when the titles changed.
    pub fn sway_events(&mut self) -> bool {
        let Some(ipc) = self.ipc.as_mut() else { return false };
        let mut events = Vec::new();
        let alive = ipc.drain_each(|ty, body| events.push((ty, body.to_vec())));
        if !alive {
            self.ipc = None;
        }
        let before = self.focus.clone();
        let mut reread = false;
        // Under SwayFX, Lite windows blur only while the theme's glass is on
        // (sway-swayfx.conf turns it on for every new one).
        let mut glass = Vec::new();
        for (ty, body) in events {
            match ty {
                sway::EVENT_WINDOW => {
                    let Some((change, w)) = sway::window_event(&body) else { continue };
                    let mine = self.focus.as_ref().is_some_and(|f| f.con == w.id);
                    if change == "new" && w.app_id.starts_with("lite-") && lite_ui::glass::swayfx() && !lite_ui::glass::compositor_blur() {
                        glass.push(format!("[con_id={}] blur disable", w.id));
                    }
                    if let Some(ipc) = self.ipc.as_mut() {
                        self.tiler.event(ipc, &change, w.id, &w.app_id);
                    }
                    match change.as_str() {
                        "focus" => self.focus = Some(focus_of(w)),
                        "close" if mine => self.focus = None,
                        "fullscreen_mode" if mine => {
                            if let Some(f) = self.focus.as_mut() {
                                f.fullscreen = w.fullscreen;
                            }
                        }
                        _ => {}
                    }
                }
                // Another workspace: its focused window, or none (rare: read the tree).
                sway::EVENT_WORKSPACE => match sway::workspace_change(&body).as_deref() {
                    Some("focus") => {
                        reread = true;
                        self.tiler.moved();
                    }
                    // sway read its config again, which has none of the bar's rules.
                    Some("reload") => {
                        if let Some(ipc) = self.ipc.as_mut() {
                            self.tiler.configure(ipc);
                        }
                    }
                    _ => {}
                },
                sway::EVENT_BINDING => {
                    let (Some(c), Some(ipc)) = (sway::binding_command(&body), self.ipc.as_mut()) else { continue };
                    if self.tiler.super_key(ipc, &c) {
                        bus::send_or_start(bus::LAUNCHER, "toggle");
                    }
                }
                _ => {}
            }
        }
        if let Some(ipc) = self.ipc.as_mut() {
            for c in &glass {
                ipc.command(c);
            }
        }
        if reread {
            if let Some(ipc) = self.ipc.as_mut() {
                self.focus = ipc.windows().into_iter().find(|w| w.focused).map(focus_of);
            }
        }
        let con = |f: &Option<Focus>| f.as_ref().map(|f| f.con);
        self.follow(con(&self.focus) != con(&before));
        self.focus != before
    }

    /// Reads the focused window's desktop entry if it is not known yet.
    fn resolve(&mut self) {
        let Some(f) = self.focus.as_ref() else { return };
        if self.found.iter().any(|(id, _)| *id == f.app_id) {
            return;
        }
        let one = apps::find(&f.app_id, i18n::language());
        if one.is_none() && self.apps.is_none() {
            self.apps = Some(apps::load(i18n::language()));
        }
        if self.found.len() >= FOUND_MAX {
            self.found.remove(0);
        }
        self.found.push((f.app_id.clone(), one));
    }

    /// The focused window's desktop entry, once [`Self::resolve`]d.
    fn app(&self) -> Option<&DesktopApp> {
        let f = self.focus.as_ref()?;
        match self.found.iter().find(|(id, _)| *id == f.app_id) {
            Some((_, Some(a))) => Some(a),
            _ => self.apps.as_ref()?.iter().find(|a| a.owns(&f.app_id)),
        }
    }

    /// The window's name: its desktop entry's, else its app id.
    fn name(&mut self) -> String {
        let id = self.focus.as_ref().map(|f| f.app_id.clone()).unwrap_or_default();
        self.resolve();
        match self.app() {
            Some(a) => a.name.clone(),
            None => id.rsplit('.').next().unwrap_or("").to_string(),
        }
    }

    /// The menus in the bar: all but the app's own rows, which the name's has.
    fn bar_menus(&self) -> impl Iterator<Item = (usize, &BarMenu)> {
        self.menus.iter().enumerate().filter(|(_, m)| m.title != Title::App)
    }

    /// Paints the titles from `x`, no further than `max_x`, on a bar `h` tall.
    pub fn paint_titles(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, max_x: f32, h: f32) {
        self.slots.clear();
        if self.focus.is_none() || self.mode == Mode::Off {
            return;
        }
        let name = self.name();
        let room = (max_x - x - ICON - 22.0).min(NAME_MAX);
        if room < 24.0 {
            return;
        }
        let r = (x, 3.0, ICON + text.width(&name, TEXT, Weight::Medium).min(room) + 22.0, h - 6.0);
        self.plate(cv, r, Slot::Name);
        let cy = h / 2.0;
        // `name` read the desktop entries: the icon comes from the same one.
        app_icon(cv, text, self.app(), &name, x + 8.0, (cy - ICON / 2.0).round(), ICON);
        text.draw_fit(cv, &name, x + 8.0 + ICON + 7.0, (cy + 4.5).round(), TEXT, Weight::Medium, c("bar.text"), room);
        self.slots.push((r, Slot::Name));
        if self.mode != Mode::Menubar {
            return;
        }
        let titles: Vec<(usize, String, f32)> = self
            .bar_menus()
            .map(|(i, m)| {
                let l = m.title.label();
                let w = (text.width(&l, TEXT, Weight::Regular) + 2.0 * PAD).round();
                (i, l, w)
            })
            .collect();
        let more = t("common.more");
        let more_w = (text.width(more, TEXT, Weight::Regular) + 2.0 * PAD).round();
        let widths: Vec<f32> = titles.iter().map(|t| t.2).collect();
        let n = fitting(&widths, more_w, max_x - r.0 - r.2 - 2.0);
        let mut x = r.0 + r.2 + 2.0;
        let mut put = |me: &mut WindowMenu, label: &str, w: f32, slot: Slot| {
            let r = (x, 3.0, w, h - 6.0);
            me.plate(cv, r, slot);
            text.draw(cv, label, (x + PAD).round(), (cy + 4.5).round(), TEXT, Weight::Regular, c("bar.text"));
            me.slots.push((r, slot));
            x += w;
        };
        for (i, label, w) in &titles[..n] {
            put(self, label, *w, Slot::Menu(*i));
        }
        if let Some((i, ..)) = titles.get(n) {
            if x_fits(max_x, r, &widths[..n], more_w) {
                put(self, more, more_w, Slot::More(*i));
            }
        }
    }

    /// The plate under a title: lit while its menu is open or the pointer is on it.
    fn plate(&self, cv: &mut Canvas, r: R, slot: Slot) {
        match &self.open {
            Some(o) if o.slot == slot => widgets::highlight(cv, r, 8.0, n("bar.open"), 1.0),
            _ => widgets::highlight(cv, r, 8.0, n("bar.hover"), if self.hover == Some(slot) { 1.0 } else { 0.0 }),
        }
    }

    fn slot_at(&self, x: f32, y: f32) -> Option<Slot> {
        self.slots.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, s)| *s)
    }

    fn rect_of(&self, slot: Slot) -> Option<R> {
        self.slots.iter().find(|(_, s)| *s == slot).map(|(r, _)| *r)
    }

    /// What the titles cover, to repaint them alone.
    pub fn area(&self) -> Option<R> {
        self.slots.iter().map(|(r, _)| *r).reduce(geom::union)
    }

    /// The pointer moved on the bar; true when a title's look changed.
    pub fn hover_at(&mut self, at: Option<(f32, f32)>) -> bool {
        let on = at.and_then(|(x, y)| self.slot_at(x, y));
        std::mem::replace(&mut self.hover, on) != on
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn is_menu(&self, id: Id) -> bool {
        self.open.as_ref().is_some_and(|o| o.id == id)
    }

    /// A press at (`x`, `y`) on the bar: opens the menu of the title there.
    pub fn press<A: App>(&mut self, cx: &mut Cx<A>, x: f32, y: f32) -> bool {
        let (Some(slot), Some(focus)) = (self.slot_at(x, y), self.focus.as_ref()) else { return false };
        if self.open.is_some() {
            self.close(cx);
            return true;
        }
        if self.mode == Mode::Single && focus.lite() {
            app::send(&focus.app_id, &format!("{} ask {}", chrome::MSG, bus::BAR));
        }
        // The panels close: one menu or panel at a time.
        for p in [bus::LAUNCHER, bus::QUICK, bus::POWER] {
            bus::send(p, "close");
        }
        let id = cx.create(LayerSpec {
            layer: Layer::Overlay,
            namespace: "lite-bar-menu",
            anchor: Anchor::all(),
            size: (0, 0),
            exclusive: -1,
            margin: (0, 0, 0, 0),
            keyboard: KeyboardInteractivity::Exclusive,
        });
        cx.set_tint(id, self.tone.over(self.focus.as_ref().map(|f| f.app_id.as_str()), bus::BAR));
        self.hover = None;
        self.open = Some(Open { id, slot, menu: None, bounds: (0.0, 0.0) });
        true
    }

    /// ` lite-music`: the end of a message that opens a panel, the app of the window in use
    /// for its tone, ` -` for another toolkit's. Nothing when the bar knows of no window.
    pub fn over(&self) -> String {
        self.focus.as_ref().map(|f| format!(" {}", if f.lite() { &f.app_id } else { "-" })).unwrap_or_default()
    }

    /// Reads a message: whether it was the tone of the window. Only its menus stand in it.
    pub fn take_tone<A: App>(&mut self, cx: &mut Cx<A>, msg: &str) -> bool {
        let Some(tint) = self.tone.message(msg) else { return msg.starts_with("tone is ") };
        if let Some(o) = &self.open {
            cx.set_tint(o.id, tint);
        }
        true
    }

    pub fn close<A: App>(&mut self, cx: &mut Cx<A>) {
        if let Some(o) = self.open.take() {
            cx.destroy(o.id);
        }
        if self.mode == Mode::Single {
            self.take(Vec::new());
        }
    }

    /// The menu's surface got its size: build the menu.
    pub fn configured<A: App>(&mut self, cx: &mut Cx<A>, text: &Text, id: Id, w: u32, h: u32) {
        if let Some(o) = self.open.as_mut().filter(|o| o.id == id) {
            o.bounds = (w as f32, h as f32);
            self.build(text);
            cx.mark(id);
        }
    }

    /// The rows of the menu under `slot`.
    fn rows(&mut self, slot: Slot) -> Vec<Entry> {
        let name = self.name();
        let full = self.focus.as_ref().is_some_and(|f| f.fullscreen || self.peeking == Some(f.con));
        let sub = |m: &BarMenu| Entry::Submenu(Item { label: m.title.label(), ..Item::default() }, m.rows.clone());
        match slot {
            Slot::Menu(i) => self.menus.get(i).map(|m| m.rows.clone()).unwrap_or_default(),
            Slot::More(i) => self.bar_menus().filter(|(k, _)| *k >= i).map(|(_, m)| sub(m)).collect(),
            Slot::Name => name_rows(&name, full, &self.menus, self.mode == Mode::Single),
        }
    }

    /// Builds the open menu under its title.
    fn build(&mut self, text: &Text) {
        let Some((slot, bounds)) = self.open.as_ref().map(|o| (o.slot, o.bounds)) else { return };
        let (rows, anchor) = (self.rows(slot), self.rect_of(slot));
        let Some(o) = self.open.as_mut() else { return };
        o.menu = anchor.filter(|_| !rows.is_empty() && bounds.0 > 0.0).map(|a| ContextMenu::bar(text, rows, a.0 - 6.0, BAR_H as f32 + 6.0, bounds));
    }

    /// Goes to the menu under `slot` with one open.
    fn go<A: App>(&mut self, cx: &mut Cx<A>, text: &Text, slot: Slot) {
        let Some(o) = self.open.as_mut() else { return };
        let (id, before) = (o.id, o.menu.as_ref().map(ContextMenu::area));
        o.slot = slot;
        self.build(text);
        let after = self.open.as_ref().and_then(|o| o.menu.as_ref()).map(ContextMenu::area);
        for a in [before, after].into_iter().flatten() {
            cx.mark_area(id, a);
        }
        if let Some(a) = self.area() {
            cx.mark_area(0, a);
        }
    }

    /// `app-menu items <app> <json>`: a window's menus. `None`: not that message;
    /// else whether the titles are to be painted again.
    pub fn message<A: App>(&mut self, cx: &mut Cx<A>, text: &Text, msg: &str) -> Option<bool> {
        let (from, items) = chrome::items(msg)?;
        let wanted = self.focus.as_ref().is_some_and(|f| f.app_id == from) && (self.watched.is_some() || self.open.is_some());
        if !wanted || items == self.own {
            return Some(false);
        }
        let titles = |m: &WindowMenu| m.menus.iter().map(|m| m.title.clone()).collect::<Vec<_>>();
        let before = titles(self);
        self.take(items);
        let changed = before != titles(self);
        // The open menu shows the change too; when the titles moved, it closes.
        if let Some(o) = self.open.as_ref() {
            if changed && o.slot != Slot::Name {
                self.close(cx);
            } else {
                let (id, slot) = (o.id, o.slot);
                let was = o.menu.as_ref().map(|m| (m.hover, m.entries.len()));
                self.go(cx, text, slot);
                // The row under the pointer stays marked.
                if let (Some((hover, len)), Some(m)) = (was, self.open.as_mut().and_then(|o| o.menu.as_mut())) {
                    if m.entries.len() == len {
                        m.hover = hover;
                    }
                }
                cx.mark(id);
            }
        }
        Some(changed)
    }

    pub fn paint(&self, id: Id, cv: &mut Canvas, text: &mut Text) {
        if let Some(m) = self.open.as_ref().filter(|o| o.id == id).and_then(|o| o.menu.as_ref()) {
            m.paint(cv, text);
        }
    }

    pub fn pointer<A: App>(&mut self, cx: &mut Cx<A>, text: &Text, ev: Pointer) {
        let Some(o) = self.open.as_ref() else { return };
        let (id, slot) = (o.id, o.slot);
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                // The menu's surface lies over the bar too: another title opens its menu.
                if let Some(to) = self.slot_at(x, y).filter(|s| *s != slot) {
                    return self.go(cx, text, to);
                }
                let Some(m) = self.open.as_mut().and_then(|o| o.menu.as_mut()) else { return };
                let (before, lit) = (m.area(), m.lit());
                if m.pointer(text, x, y) {
                    moved(cx, id, m, before, lit);
                }
            }
            Pointer::Press { x, y, .. } => {
                if self.slot_at(x, y).is_some() {
                    return self.close(cx);
                }
                let Some(m) = self.open.as_mut().and_then(|o| o.menu.as_mut()) else { return self.close(cx) };
                match m.click(text, x, y) {
                    Click::Item(action) => self.choose(cx, action),
                    Click::Inside => {
                        let a = m.area();
                        cx.mark_area(id, a);
                    }
                    Click::Outside => self.close(cx),
                }
            }
            Pointer::Scroll { dy } => {
                let Some((_, x, y)) = cx.pointer() else { return };
                let Some(m) = self.open.as_mut().and_then(|o| o.menu.as_mut()) else { return };
                let before = m.area();
                if m.scroll(x, y, dy) {
                    cx.mark_area(id, before);
                }
            }
            _ => {}
        }
    }

    /// A key while a menu is open.
    pub fn key<A: App>(&mut self, cx: &mut Cx<A>, text: &Text, key: &Key) {
        let Some(o) = self.open.as_mut() else { return };
        let id = o.id;
        let Some(m) = o.menu.as_mut() else {
            if key.code == lite_ui::keys::code::ESC {
                self.close(cx);
            }
            return;
        };
        let (before, lit) = (m.area(), m.lit());
        let scrolled = m.scrolls();
        match m.key(text, key) {
            Nav::Item(action) => self.choose(cx, action),
            Nav::Moved if scrolled => cx.mark_area(id, geom::union(before, m.area())),
            Nav::Moved => moved(cx, id, m, before, lit),
            n @ (Nav::Before | Nav::After) => {
                let slot = o.slot;
                let len = self.slots.len();
                let Some(at) = self.slots.iter().position(|(_, s)| *s == slot).filter(|_| len > 1) else { return };
                let to = self.slots[if n == Nav::After { (at + 1) % len } else { (at + len - 1) % len }].1;
                self.go(cx, text, to);
                if let Some(m) = self.open.as_mut().and_then(|o| o.menu.as_mut()) {
                    m.first();
                }
            }
            Nav::Close => self.close(cx),
            Nav::None => {}
        }
    }

    /// Runs the row `action` of the open menu and closes it.
    fn choose<A: App>(&mut self, cx: &mut Cx<A>, action: u32) {
        let Some(focus) = self.focus.clone() else { return self.close(cx) };
        let entry = action.checked_sub(APP).and_then(|i| self.own.get(i as usize)).map(|e| e.id);
        self.close(cx);
        match action {
            // Leaving full screen while the bar is over the window: as it was, windowed.
            FULLSCREEN if self.peeking == Some(focus.con) => self.leave = true,
            FULLSCREEN => self.sway(&format!("[con_id={}] fullscreen toggle", focus.con)),
            // sway asks the window to close: the app's own close path runs.
            CLOSE => self.sway(&format!("[con_id={}] kill", focus.con)),
            _ => {
                if let Some(id) = entry {
                    app::send(&focus.app_id, &format!("{} run {id}", chrome::MSG));
                }
            }
        }
    }

    /// The focused window, when it is full screen.
    pub fn fullscreen(&self) -> Option<i64> {
        self.focus.as_ref().filter(|f| f.fullscreen).map(|f| f.con)
    }

    /// Runs the bar's peek over a full screen window on this sway connection.
    pub fn peek(&mut self, peek: &mut crate::peek::Peek, held: bool) {
        let (full, focused) = (self.fullscreen(), self.focus.as_ref().map(|f| f.con));
        let Some(ipc) = self.ipc.as_mut() else { return };
        if std::mem::take(&mut self.leave) {
            peek.give_back(ipc, false);
        }
        peek.tick(ipc, full, focused, held);
        self.peeking = peek.window();
    }

    fn sway(&mut self, cmd: &str) {
        if let Some(ipc) = self.ipc.as_mut() {
            ipc.command(cmd);
        }
    }
}

/// Another row of `m` is lit: paints the two rows, or all of it with its submenu when that
/// came or went. `before` and `lit`: what it covered and which row was.
fn moved<A: App>(cx: &mut Cx<A>, id: Id, m: &ContextMenu, before: R, lit: Option<R>) {
    if m.area() != before {
        return cx.mark_area(id, geom::union(before, m.area()));
    }
    for r in [lit, m.lit()].into_iter().flatten() {
        cx.mark_area(id, r);
    }
}

/// How many titles of `widths` fit in `room`, leaving space for a "More" title of
/// `more` when some do not.
fn fitting(widths: &[f32], more: f32, room: f32) -> usize {
    if widths.iter().sum::<f32>() <= room {
        return widths.len();
    }
    let mut used = more;
    widths.iter().take_while(|w| {
        used += **w;
        used <= room
    }).count()
}

/// Whether "More" itself fits after the name (`name`) and the `shown` titles.
fn x_fits(max_x: f32, name: R, shown: &[f32], more: f32) -> bool {
    name.0 + name.2 + 2.0 + shown.iter().sum::<f32>() + more <= max_x
}

/// The name's menu: the app's own rows, then the window's. `all` (the single
/// menu) puts the other menus in it too: the named ones as submenus, what a window
/// gave no place as rows, sections first.
fn name_rows(name: &str, full: bool, menus: &[BarMenu], all: bool) -> Vec<Entry> {
    let mut v = Vec::new();
    let group = |v: &mut Vec<Entry>, rows: Vec<Entry>| {
        if !rows.is_empty() {
            if v.iter().any(|e| !matches!(e, Entry::Heading(_))) {
                v.push(Entry::Separator);
            }
            v.extend(rows);
        }
    };
    if all {
        v.push(Entry::Heading(name.to_string()));
        let named = |m: &&BarMenu| !matches!(m.title, Title::App | Title::Sections | Title::Tools);
        group(&mut v, menus.iter().filter(named).map(|m| Entry::Submenu(Item { label: m.title.label(), ..Item::default() }, m.rows.clone())).collect());
        for m in menus.iter().filter(|m| matches!(m.title, Title::Sections | Title::Tools)) {
            group(&mut v, m.rows.clone());
        }
    }
    for m in menus.iter().filter(|m| m.title == Title::App) {
        group(&mut v, m.rows.clone());
    }
    let label = if full { t("ctx.exitFullscreen") } else { t("ctx.fullscreen") };
    group(
        &mut v,
        vec![
            Entry::Item(Item::new(FULLSCREEN, label, if full { "ui/compress" } else { "ui/expand" }).checked(full)),
            Entry::Item(Item::new(CLOSE, t("touchbar.closeWindow"), "ui/close")),
        ],
    );
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_ui::chrome::Spot;

    fn ids(v: &[Entry]) -> Vec<u32> {
        v.iter().filter_map(|e| if let Entry::Item(i) = e { Some(i.id) } else { None }).collect()
    }

    #[test]
    fn a_window_without_entries_gets_the_window_rows() {
        assert_eq!(ids(&name_rows("foot", false, &[], false)), [FULLSCREEN, CLOSE]);
        let one = name_rows("foot", true, &[], true);
        assert!(matches!(&one[..], [Entry::Heading(s), Entry::Item(f), Entry::Item(_)] if s == "foot" && f.checked));
    }

    #[test]
    fn the_names_menu_holds_the_apps_own_rows() {
        let own = [
            MenuEntry::action(0, "Settings", None).at(Spot::new(Title::App)),
            MenuEntry::action(1, "New", None).at(Spot::new(Title::File)),
            MenuEntry::section(2, "All", None, true),
        ];
        let menus = chrome::tree(&own, APP);
        let v = name_rows("Notes", false, &menus, false);
        assert!(matches!(&v[..], [Entry::Item(s), Entry::Separator, Entry::Item(_), Entry::Item(_)] if s.id == APP));
        // The single menu: the File menu inside, the section as a row.
        let v = name_rows("Notes", false, &menus, true);
        assert!(matches!(&v[1], Entry::Submenu(it, rows) if !it.label.is_empty() && rows.len() == 1));
        assert_eq!(ids(&v), [APP + 2, APP, FULLSCREEN, CLOSE]);
    }

    #[test]
    fn titles_without_room_go_into_more() {
        let w = [40.0, 40.0, 40.0, 60.0];
        assert_eq!(fitting(&w, 50.0, 180.0), 4);
        assert_eq!(fitting(&w, 50.0, 179.0), 3);
        assert_eq!(fitting(&w, 50.0, 100.0), 1);
        assert_eq!(fitting(&w, 50.0, 60.0), 0);
        assert_eq!(fitting(&[], 50.0, 0.0), 0);
    }
}
