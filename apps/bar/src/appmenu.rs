//! The focused window's menu at the left of the bar (LiteAura: `hudWindowMenu.js`,
//! the `single` style).
//!
//! The trigger is the focused window's icon and name. A click opens a menu of
//! what the window can do: its sections (the current one checked) and actions,
//! which a Lite app publishes through its message socket (lite-ui `chrome`:
//! `app-menu ask lite-bar`, answered with `app-menu items <app> <json>`, run with
//! `app-menu run <id>`), then Full screen and Close window, done through sway so
//! they work for every window (foot, Flatpak apps). A window that publishes
//! nothing gets only those two.
//!
//! Cost: the focused window comes from sway's events on a subscribed socket
//! (no polling); a window's desktop entry is read when it first gets the
//! focus (`<app_id>.desktop` alone; all entries only when no file has that
//! name) and kept; the menu is built only when it opens.

use lite_core::apps::{self, App as DesktopApp};
use lite_core::theme::{app_icon, c, n};
use lite_core::{bus, sway};
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer};
use lite_ui::chrome::{self, MenuEntry};
use lite_ui::i18n::{self, t};
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::{inside, widgets, Canvas, Text, Weight, R};

/// Menu ids of the window rows; the app's entries are `APP + index`.
const FULLSCREEN: u32 = 1;
const CLOSE: u32 = 2;
const APP: u32 = 1000;
/// The trigger's icon and its widest name.
const ICON: f32 = 18.0;
const NAME_MAX: f32 = 180.0;

/// The window with the focus, as sway reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct Focus {
    pub con: i64,
    pub app_id: String,
    pub fullscreen: bool,
}

struct Open {
    id: Id,
    menu: Option<ContextMenu>,
    anchor: R,
    bounds: (f32, f32),
    focus: Focus,
    /// The window's own entries, once it answered.
    entries: Vec<MenuEntry>,
}

/// How many windows' desktop entries the bar keeps.
const FOUND_MAX: usize = 8;

pub struct WindowMenu {
    ipc: Option<sway::Ipc>,
    pub focus: Option<Focus>,
    /// Desktop entries found by app id (`None`: the app id has no file of its
    /// own), a few, kept for their names and rendered icons.
    found: Vec<(String, Option<DesktopApp>)>,
    /// All desktop entries, read only for an app id without a file of its own.
    apps: Option<Vec<DesktopApp>>,
    /// Where the trigger was drawn (empty while no window has the focus).
    pub trigger: Option<R>,
    pub hover: bool,
    open: Option<Open>,
}

impl WindowMenu {
    pub fn new() -> WindowMenu {
        let mut ipc = sway::Ipc::connect();
        let focus = ipc.as_mut().and_then(|i| i.windows().into_iter().find(|w| w.focused)).map(|w| Focus { con: w.id, app_id: w.app_id, fullscreen: w.fullscreen });
        WindowMenu { ipc, focus, found: Vec::new(), apps: None, trigger: None, hover: false, open: None }
    }

    /// The sway events socket, to wait on.
    pub fn fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        use std::os::fd::AsFd;
        self.ipc.as_ref().map(|i| i.events.as_fd())
    }

    /// Reads sway's events; true when the trigger changed.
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
                    match change.as_str() {
                        "focus" => self.focus = Some(Focus { con: w.id, app_id: w.app_id, fullscreen: w.fullscreen }),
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
                sway::EVENT_WORKSPACE if sway::workspace_change(&body).as_deref() == Some("focus") => reread = true,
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
                self.focus = ipc.windows().into_iter().find(|w| w.focused).map(|w| Focus { con: w.id, app_id: w.app_id, fullscreen: w.fullscreen });
            }
        }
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

    /// Paints the trigger from `x`, no further than `max_x`, on a bar `h` tall.
    pub fn paint_trigger(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, max_x: f32, h: f32) {
        self.trigger = None;
        if self.focus.is_none() {
            return;
        }
        let name = self.name();
        let room = (max_x - x - ICON - 22.0).min(NAME_MAX);
        if room < 24.0 {
            return;
        }
        let tw = text.width(&name, 13.0, Weight::Medium).min(room);
        let r = (x, 3.0, ICON + tw + 22.0, h - 6.0);
        let open = self.open.is_some();
        if open {
            widgets::highlight(cv, r, 8.0, n("bar.open"), 1.0);
        } else {
            widgets::highlight(cv, r, 8.0, n("bar.hover"), if self.hover { 1.0 } else { 0.0 });
        }
        let cy = h / 2.0;
        // `name` read the desktop entries: the icon comes from the same one.
        app_icon(cv, text, self.app(), &name, x + 8.0, (cy - ICON / 2.0).round(), ICON);
        text.draw_fit(cv, &name, x + 8.0 + ICON + 7.0, (cy + 4.5).round(), 13.0, Weight::Medium, c("bar.text"), room);
        self.trigger = Some(r);
    }

    /// The pointer moved on the bar; true when the trigger's look changed.
    pub fn hover_at(&mut self, at: Option<(f32, f32)>) -> bool {
        let on = matches!((at, self.trigger), (Some((x, y)), Some(r)) if inside(r, x, y));
        let changed = on != self.hover;
        self.hover = on;
        changed
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn is_menu(&self, id: Id) -> bool {
        self.open.as_ref().is_some_and(|o| o.id == id)
    }

    /// A press at (`x`, `y`) on the bar: opens the menu when it is on the trigger.
    pub fn press<A: App>(&mut self, cx: &mut Cx<A>, x: f32, y: f32) -> bool {
        let (Some(r), Some(focus)) = (self.trigger, self.focus.clone()) else { return false };
        if !inside(r, x, y) {
            return false;
        }
        if self.open.is_some() {
            self.close(cx);
            return true;
        }
        // Ask a Lite app for its sections and actions; others have none.
        if focus.app_id.starts_with("lite-") && focus.app_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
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
        self.open = Some(Open { id, menu: None, anchor: r, bounds: (0.0, 0.0), focus, entries: Vec::new() });
        true
    }

    pub fn close<A: App>(&mut self, cx: &mut Cx<A>) {
        if let Some(o) = self.open.take() {
            cx.destroy(o.id);
        }
    }

    /// The menu's surface got its size: build the menu.
    pub fn configured<A: App>(&mut self, cx: &mut Cx<A>, text: &Text, id: Id, w: u32, h: u32) {
        if !self.is_menu(id) {
            return;
        }
        let name = self.name();
        let Some(o) = self.open.as_mut() else { return };
        o.bounds = (w as f32, h as f32);
        o.menu = Some(ContextMenu::open(text, entries(&name, &o.focus, &o.entries), o.anchor, o.bounds));
        cx.mark(id);
    }

    /// `app-menu items <app> <json>`: the window's answer. True when it was one.
    pub fn message<A: App>(&mut self, cx: &mut Cx<A>, text: &Text, msg: &str) -> bool {
        let Some((from, items)) = chrome::items(msg) else { return false };
        let name = self.name();
        let Some(o) = self.open.as_mut() else { return true };
        if from != o.focus.app_id {
            return true;
        }
        o.entries = items;
        if o.menu.is_some() {
            o.menu = Some(ContextMenu::open(text, entries(&name, &o.focus, &o.entries), o.anchor, o.bounds));
            cx.mark(o.id);
        }
        true
    }

    pub fn paint(&self, id: Id, cv: &mut Canvas, text: &mut Text) {
        if let Some(m) = self.open.as_ref().filter(|o| o.id == id).and_then(|o| o.menu.as_ref()) {
            m.paint(cv, text);
        }
    }

    pub fn pointer<A: App>(&mut self, cx: &mut Cx<A>, text: &Text, ev: Pointer) {
        let Some(o) = self.open.as_mut() else { return };
        let Some(m) = o.menu.as_mut() else { return };
        let id = o.id;
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let before = m.area();
                if m.pointer(text, x, y) {
                    cx.mark_area(id, lite_ui::geom::union(before, m.area()));
                }
            }
            Pointer::Press { x, y, .. } => match m.click(text, x, y) {
                Click::Item(action) => {
                    let (focus, entries) = (o.focus.clone(), std::mem::take(&mut o.entries));
                    self.close(cx);
                    self.run(&focus, &entries, action);
                }
                Click::Inside => {
                    let a = m.area();
                    cx.mark_area(id, a);
                }
                Click::Outside => self.close(cx),
            },
            _ => {}
        }
    }

    fn run(&mut self, focus: &Focus, own: &[MenuEntry], action: u32) {
        let sway = |w: &mut WindowMenu, cmd: String| {
            if let Some(ipc) = w.ipc.as_mut() {
                ipc.command(&cmd);
            }
        };
        match action {
            FULLSCREEN => sway(self, format!("[con_id={}] fullscreen toggle", focus.con)),
            // sway asks the window to close: the app's own close path runs.
            CLOSE => sway(self, format!("[con_id={}] kill", focus.con)),
            a if a >= APP => {
                if let Some(e) = own.get((a - APP) as usize) {
                    app::send(&focus.app_id, &format!("{} run {}", chrome::MSG, e.id));
                }
            }
            _ => {}
        }
    }
}

/// A catalog icon name the menu can hold (`Item::icon` is `&'static`): the
/// names an app sends are few, each kept once.
fn icon_name(name: &str) -> &'static str {
    thread_local! {
        static NAMES: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    NAMES.with(|n| {
        let mut n = n.borrow_mut();
        if let Some(s) = n.iter().find(|s| **s == name) {
            return *s;
        }
        let s: &'static str = Box::leak(name.to_string().into_boxed_str());
        n.push(s);
        s
    })
}

/// The menu: the window's name, its sections, its actions, then the window rows.
fn entries(name: &str, focus: &Focus, own: &[MenuEntry]) -> Vec<Entry> {
    let mut v = vec![Entry::Heading(name.to_string())];
    let item = |i: usize, e: &MenuEntry| {
        let mut it = Item { id: APP + i as u32, label: e.label.clone(), checked: e.on, disabled: e.disabled, ..Item::default() };
        it.icon = e.icon.as_deref().map(icon_name);
        Entry::Item(it)
    };
    let sections: Vec<Entry> = own.iter().enumerate().filter(|(_, e)| e.section).map(|(i, e)| item(i, e)).collect();
    let actions: Vec<Entry> = own.iter().enumerate().filter(|(_, e)| !e.section).map(|(i, e)| item(i, e)).collect();
    if !sections.is_empty() {
        v.push(Entry::Heading(t("hud.windowSections").to_string()));
        v.extend(sections);
    }
    if !actions.is_empty() {
        if v.len() > 1 {
            v.push(Entry::Separator);
        }
        v.extend(actions);
    }
    if v.len() > 1 {
        v.push(Entry::Separator);
    }
    v.push(Entry::Heading(t("hud.windowGroup").to_string()));
    let full = if focus.fullscreen { t("ctx.exitFullscreen") } else { t("ctx.fullscreen") };
    v.push(Entry::Item(Item::new(FULLSCREEN, full, if focus.fullscreen { "ui/compress" } else { "ui/expand" }).checked(focus.fullscreen)));
    v.push(Entry::Item(Item::new(CLOSE, t("touchbar.closeWindow"), "ui/close")));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focus() -> Focus {
        Focus { con: 7, app_id: "lite-notes".into(), fullscreen: false }
    }

    #[test]
    fn a_window_without_entries_gets_the_window_rows() {
        let v = entries("foot", &focus(), &[]);
        let ids: Vec<u32> = v.iter().filter_map(|e| if let Entry::Item(i) = e { Some(i.id) } else { None }).collect();
        assert_eq!(ids, vec![FULLSCREEN, CLOSE]);
        assert!(matches!(&v[0], Entry::Heading(s) if s == "foot"));
    }

    #[test]
    fn sections_then_actions_then_the_window() {
        let own = vec![
            MenuEntry::action(5, "New", Some("ui/plus")),
            MenuEntry::section(1, "All", None, true),
            MenuEntry::section(2, "Archive", None, false),
        ];
        let v = entries("Notes", &Focus { fullscreen: true, ..focus() }, &own);
        let items: Vec<(u32, bool)> = v.iter().filter_map(|e| if let Entry::Item(i) = e { Some((i.id, i.checked)) } else { None }).collect();
        // Sections first (in their order), then actions, then the window rows.
        assert_eq!(items, vec![(APP + 1, true), (APP + 2, false), (APP, false), (FULLSCREEN, true), (CLOSE, false)]);
        assert_eq!(icon_name("ui/plus"), icon_name("ui/plus"));
        assert!(std::ptr::eq(icon_name("ui/plus"), icon_name("ui/plus")));
    }
}
