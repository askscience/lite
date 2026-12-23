//! lite-dock: pinned and running apps at the bottom of the screen.
//!
//! Pinned apps come first (in the user's order), then running apps that are not
//! pinned. Left click opens the app, or focuses it, or goes to its next window; middle
//! click opens a new one; right click opens the app's menu (LiteAura's tray menu:
//! Open or New window, Keep in the dock, Full screen, Close window, Close all
//! windows), whose window rows go through sway.
//!
//! With intellihide the dock slides away while a window covers it and comes back when
//! the pointer touches the bottom edge. It slides by its layer margin, so the
//! compositor moves the picture and nothing is repainted. Hidden, it is a transparent
//! strip along the whole bottom edge.
//!
//! The AI button comes first (when lite-chat is installed): LiteAura's voice
//! bar made round, with its gestures, its dots and its right-click menu
//! ([`ai`], lite-ui's `orb`). It talks to lite-chat with `ai ...` messages.
//!
//! Messages: `reload` (settings or installed apps changed); `ai ...` from
//! lite-chat (docs/messages.md).

mod ai;

use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

use lite_core::apps::{self, App as DesktopApp};
use lite_core::settings::DOCK_SIZES;
use lite_core::theme::{app_icon, n};
use lite_core::{bus, sway, Settings};
use lite_ui::i18n;
use lite_ui::anim::{self, Anim, Ease, Fades};
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use lite_ui::canvas::{fill_circle, fill_rect};
use lite_ui::dots::now_ms;
use lite_ui::menu::{Click, ContextMenu, Entry, Item as MenuItem};
use lite_ui::{inside, keys, overlaps, widgets, Canvas, Key, Text, R};

/// Space around the dock body inside its surface (shadow).
const PAD: f32 = 8.0;
/// Gap between the dock body and the screen edge; part of the surface, so the
/// pointer resting on the edge is still on the dock.
const MARGIN: i32 = 6;

/// One dock slot: a pinned app and/or the windows of an app.
#[derive(PartialEq)]
struct Item {
    app: Option<usize>,
    app_id: String,
    pinned: bool,
    windows: Vec<i64>,
    focused: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Geom {
    w: u32,
    h: u32,
    shown: bool,
    exclusive: i32,
}

struct Dock {
    text: Text,
    settings: Settings,
    apps: Vec<DesktopApp>,
    ipc: Option<sway::Ipc>,
    windows: Vec<sway::Win>,
    output: (u32, u32),
    items: Vec<Item>,
    hits: Vec<(R, usize)>,
    fx: Fades<usize>,
    fx_running: bool,
    id: Option<Id>,
    geom: Option<Geom>,
    pointer_in: bool,
    hide_at: Option<Instant>,
    /// 0 shown, 1 hidden below the screen edge.
    slide: Anim,
    up: bool,
    margin: i32,
    /// The AI button (None without lite-chat).
    ai: Option<ai::Ai>,
    /// Where the AI button is on the dock surface.
    orb_rect: Option<R>,
    /// The AI button's menu: a full-screen surface while open.
    menu: Option<MenuSurface>,
    /// `ai sync` was sent (once the dock's socket listens for the answer).
    synced: bool,
    /// The dock background under the AI button, kept for its animation frames:
    /// a copy is much cheaper than the shadow and body layers on every frame.
    under_orb: Backdrop,
}

/// Pixels of a small painted area, valid for one theme generation, surface size
/// and area.
#[derive(Default)]
struct Backdrop {
    key: (u64, u32, u32, [i32; 4]),
    px: Vec<u8>,
}

/// A right-click menu (the AI button's or an app's), on its own overlay surface
/// (the dock's is too small to hold it); a click outside the menu closes it.
struct MenuSurface {
    id: Id,
    menu: Option<ContextMenu>,
    /// The button on the screen, to place the menu next to it.
    anchor: R,
    of: MenuOf,
}

/// Whose menu is open.
#[derive(Clone, Debug, PartialEq)]
enum MenuOf {
    Ai,
    /// An app of the dock, as it was when the menu opened.
    App(AppMenu),
}

/// What an app's menu acts on: its desktop entry and its windows.
#[derive(Clone, Debug, PartialEq)]
struct AppMenu {
    name: String,
    app: Option<usize>,
    pinnable: bool,
    pinned: bool,
    /// Its windows (sway container ids), the focused one first.
    windows: Vec<i64>,
    /// The first window is full screen.
    fullscreen: bool,
}

/// The app menu's rows (the AI button's are in `ai`).
mod app_id {
    pub const OPEN: u32 = 101;
    pub const NEW_WINDOW: u32 = 102;
    pub const PIN: u32 = 103;
    pub const FULLSCREEN: u32 = 104;
    pub const CLOSE: u32 = 105;
    pub const CLOSE_ALL: u32 = 106;
}

impl AppMenu {
    /// LiteAura's tray menu, for Lite: the window rows act on the focused (or
    /// first) window of the app.
    fn entries(&self) -> Vec<Entry> {
        use lite_ui::i18n::t;
        let mut v = vec![Entry::Heading(self.name.clone())];
        if self.windows.is_empty() {
            v.push(Entry::Item(MenuItem::new(app_id::OPEN, t("plugins.open"), "ui/expand").disabled(self.app.is_none())));
        } else if self.app.is_some() {
            v.push(Entry::Item(MenuItem::new(app_id::NEW_WINDOW, t("lite.window.newWindow"), "ui/plus")));
        }
        if self.pinnable {
            v.push(Entry::Item(MenuItem::new(app_id::PIN, t("lite.window.keepInDock"), "ui/pin").checked(self.pinned)));
        }
        if !self.windows.is_empty() {
            v.push(Entry::Separator);
            let full = if self.fullscreen { t("ctx.exitFullscreen") } else { t("ctx.fullscreen") };
            v.push(Entry::Item(MenuItem::new(app_id::FULLSCREEN, full, if self.fullscreen { "ui/compress" } else { "ui/expand" }).checked(self.fullscreen)));
            v.push(Entry::Item(MenuItem::new(app_id::CLOSE, t("touchbar.closeWindow"), "ui/close")));
            if self.windows.len() > 1 {
                v.push(Entry::Item(MenuItem::new(app_id::CLOSE_ALL, t("lite.window.closeAll"), "ui/close")));
            }
        }
        v
    }
}

impl Dock {
    fn icon_size(&self) -> f32 {
        DOCK_SIZES[self.settings.dock_size.min(2)]
    }

    fn refresh_windows(&mut self, cx: &mut Cx<Self>) {
        if let Some(ipc) = self.ipc.as_mut() {
            self.windows = ipc.windows();
            if let Some(size) = ipc.output_size() {
                self.output = size;
            }
        }
        self.rebuild(cx);
    }

    /// Pinned apps first, then running apps that are not pinned.
    fn rebuild(&mut self, cx: &mut Cx<Self>) {
        let mut items: Vec<Item> = Vec::new();
        for id in &self.settings.pinned {
            let app = self.apps.iter().position(|a| &a.id == id);
            if app.is_none() && !self.apps.is_empty() {
                continue; // uninstalled since it was pinned
            }
            items.push(Item { app, app_id: id.clone(), pinned: true, windows: Vec::new(), focused: false });
        }
        for w in &self.windows {
            let owner = items.iter().position(|it| match it.app {
                Some(a) => self.apps[a].owns(&w.app_id),
                None => it.app_id == w.app_id,
            });
            let idx = match owner {
                Some(i) => i,
                None => {
                    let app = self.apps.iter().position(|a| a.owns(&w.app_id));
                    items.push(Item { app, app_id: w.app_id.clone(), pinned: false, windows: Vec::new(), focused: false });
                    items.len() - 1
                }
            };
            items[idx].windows.push(w.id);
            items[idx].focused |= w.focused;
        }
        // Sway reports every focus change and title update: repaint only when the
        // dock itself changes.
        let changed = items != self.items;
        self.items = items;
        self.update(cx);
        if changed {
            if let Some(id) = self.id {
                cx.mark(id);
            }
        }
    }

    /// Where the dock would be on screen, in output coordinates.
    fn screen_rect(&self, w: u32, h: u32) -> R {
        let (sw, sh) = self.output;
        ((sw as f32 - w as f32) / 2.0, sh as f32 - h as f32, w as f32, h as f32)
    }

    /// Creates, sizes, shows or hides the dock to match settings, items and windows.
    fn update(&mut self, cx: &mut Cx<Self>) {
        if !self.settings.dock || (self.items.is_empty() && self.ai.is_none()) {
            if let Some(id) = self.id.take() {
                cx.destroy(id);
            }
            self.geom = None;
            return;
        }
        let s = self.icon_size();
        let n = (self.items.len() + self.ai.is_some() as usize) as f32;
        let body_w = 12.0 + n * (s + 10.0) - 10.0 + 12.0;
        let body_h = s + 22.0;
        let w = (body_w + 2.0 * PAD).ceil() as u32;
        let h = (body_h + 2.0 * PAD + MARGIN as f32).ceil() as u32;

        let covered = self.settings.intellihide && {
            let r = self.screen_rect(w, h);
            self.windows.iter().any(|win| {
                win.visible
                    && (win.fullscreen || overlaps(r, (win.rect.0 as f32, win.rect.1 as f32, win.rect.2 as f32, win.rect.3 as f32)))
            })
        };
        // An open menu holds the dock up, as the pointer on it does.
        let holding = self.pointer_in || self.menu.is_some() || self.hide_at.is_some_and(|t| Instant::now() < t);
        let up = !covered || holding;
        let first = self.id.is_none();
        if up != self.up {
            self.up = up;
            if up {
                self.slide.to(0.0, anim::SLOW, Ease::OutCubic);
            } else {
                self.slide.to(1.0, anim::NORMAL, Ease::InCubic);
            }
        }
        if first {
            self.slide.set(if up { 0.0 } else { 1.0 });
        }
        let exclusive = if self.settings.intellihide { 0 } else { h as i32 };
        // While up or moving, the dock has its full size and slides by its margin.
        // Once away, it is a transparent strip along the whole bottom edge.
        let full = up || self.slide.running();
        let geom = if full {
            Geom { w, h, shown: true, exclusive }
        } else {
            Geom { w: self.output.0, h: 3, shown: false, exclusive }
        };

        let id = match self.id {
            Some(id) => id,
            None => {
                self.geom = None;
                let id = cx.create_kept(LayerSpec {
                    layer: Layer::Top,
                    namespace: "lite-dock",
                    anchor: Anchor::Bottom,
                    size: (geom.w, geom.h),
                    exclusive: geom.exclusive,
                    margin: (0, 0, 0, 0),
                    keyboard: KeyboardInteractivity::None,
                });
                self.id = Some(id);
                id
            }
        };
        if self.geom != Some(geom) {
            let m = if geom.shown { -((h as f32) * self.slide.value()).round() as i32 } else { 0 };
            // Compositors with ext-background-effect blur exactly the body.
            let body = (PAD, PAD, geom.w as f32 - 2.0 * PAD, geom.h as f32 - 2.0 * PAD - MARGIN as f32);
            let areas = if geom.shown { vec![(body, lite_ui::theme::current().num("dock.radius"))] } else { Vec::new() };
            lite_ui::glass::set_region(cx, id, &areas);
            if let Some(d) = cx.win(id) {
                d.layer().set_size(geom.w, geom.h);
                d.layer().set_exclusive_zone(geom.exclusive);
                d.layer().set_margin(0, 0, m, 0);
                d.ui.wl.commit();
            }
            self.margin = m;
            self.geom = Some(geom);
            cx.mark(id);
        }
    }

    /// Moves the dock to where its slide is, by its bottom margin.
    fn slide_to_place(&mut self, cx: &mut Cx<Self>) {
        let (Some(g), Some(id)) = (self.geom, self.id) else { return };
        if !g.shown {
            return;
        }
        if !self.slide.running() && !self.up {
            // Slid away: become the thin strip that brings it back.
            return self.update(cx);
        }
        let m = -((g.h as f32) * self.slide.value()).round() as i32;
        if m != self.margin {
            let qh = cx.qh.clone();
            if let Some(d) = cx.win(id) {
                d.layer().set_margin(0, 0, m, 0);
                // A dock still fully below the screen gets no frame callbacks, so a
                // pending one must not hold the slide back: commit the move alone.
                if d.ui.frame_pending() {
                    d.ui.wl.commit();
                } else {
                    d.ui.commit_frame(&qh);
                }
            }
            self.margin = m;
        }
    }

    fn click(&mut self, cx: &mut Cx<Self>, button: u32, x: f32, y: f32) {
        if self.orb_rect.is_some_and(|r| inside(r, x, y)) {
            return self.orb_press(cx, button);
        }
        let Some(&(_, i)) = self.hits.iter().find(|(r, _)| inside(*r, x, y)) else { return };
        let item = &self.items[i];
        match button {
            BTN_RIGHT => {
                let cell = self.hits.iter().find(|(_, k)| *k == i).map(|(r, _)| *r).unwrap_or_default();
                self.open_app_menu(cx, i, cell);
            }
            BTN_MIDDLE => {
                if let Some(a) = item.app {
                    apps::launch(&self.apps[a]);
                }
            }
            _ => {
                if item.windows.is_empty() {
                    if let Some(a) = item.app {
                        apps::launch(&self.apps[a]);
                    }
                } else {
                    // Focus the app; when it already has focus, go to its next window.
                    let wins = item.windows.clone();
                    let fid = self.windows.iter().find(|w| w.focused).map(|w| w.id);
                    let target = match fid.and_then(|f| wins.iter().position(|&id| id == f)) {
                        Some(k) => wins[(k + 1) % wins.len()],
                        None => wins[0],
                    };
                    if let Some(ipc) = self.ipc.as_mut() {
                        ipc.command(&format!("[con_id={target}] focus"));
                    }
                }
            }
        }
    }
}

impl Dock {
    /// Repaints the AI button (and its ring).
    fn mark_orb(&self, cx: &mut Cx<Self>) {
        if let (Some(id), Some(r), Some(ai)) = (self.id, self.orb_rect, &self.ai) {
            cx.mark_area(id, ai.orb.area(r));
        }
    }

    fn shown(&self) -> bool {
        self.id.is_some() && self.geom.is_some_and(|g| g.shown)
    }

    /// A press on the AI button: the primary button starts a gesture, the right
    /// one opens the menu.
    fn orb_press(&mut self, cx: &mut Cx<Self>, button: u32) {
        let Some(ai) = self.ai.as_mut() else { return };
        match button {
            BTN_LEFT => {
                ai.orb.gestures.press(now_ms());
                self.mark_orb(cx);
            }
            BTN_RIGHT => self.open_menu(cx),
            _ => {}
        }
    }

    fn open_menu(&mut self, cx: &mut Cx<Self>) {
        let Some(r) = self.orb_rect else { return };
        self.open_menu_at(cx, r, MenuOf::Ai);
    }

    /// Opens the right-click menu of dock item `i`, whose cell is `cell`.
    fn open_app_menu(&mut self, cx: &mut Cx<Self>, i: usize, cell: R) {
        let Some(item) = self.items.get(i) else { return };
        let app = item.app.map(|a| &self.apps[a]);
        let name = app.map(|a| a.name.clone()).unwrap_or_else(|| item.app_id.rsplit('.').next().unwrap_or("?").to_string());
        // The focused window first: the window rows act on it.
        let mut windows = item.windows.clone();
        if let Some(k) = windows.iter().position(|w| self.windows.iter().any(|s| s.id == *w && s.focused)) {
            windows.swap(0, k);
        }
        let fullscreen = windows.first().is_some_and(|w| self.windows.iter().any(|s| s.id == *w && s.fullscreen));
        let menu = AppMenu { name, app: item.app, pinnable: item.app.is_some(), pinned: item.pinned, windows, fullscreen };
        self.open_menu_at(cx, cell, MenuOf::App(menu));
    }

    /// An app menu row was chosen.
    fn app_menu_action(&mut self, cx: &mut Cx<Self>, m: &AppMenu, action: u32) {
        let sway = |dock: &mut Dock, cmd: String| {
            if let Some(ipc) = dock.ipc.as_mut() {
                ipc.command(&cmd);
            }
        };
        match action {
            app_id::OPEN | app_id::NEW_WINDOW => {
                if let Some(a) = m.app {
                    apps::launch(&self.apps[a]);
                }
            }
            app_id::PIN => {
                // A running app without a desktop entry cannot be pinned.
                if let Some(a) = m.app {
                    let id = self.apps[a].id.clone();
                    self.settings.toggle_pin(&id);
                    self.settings.save();
                    bus::settings_changed();
                    self.rebuild(cx);
                }
            }
            app_id::FULLSCREEN => {
                if let Some(w) = m.windows.first() {
                    sway(self, format!("[con_id={w}] focus, fullscreen toggle"));
                }
            }
            app_id::CLOSE => {
                // sway asks the window to close: the app's own close path runs.
                if let Some(w) = m.windows.first() {
                    sway(self, format!("[con_id={w}] kill"));
                }
            }
            app_id::CLOSE_ALL => {
                for w in &m.windows {
                    sway(self, format!("[con_id={w}] kill"));
                }
            }
            _ => {}
        }
    }

    fn open_menu_at(&mut self, cx: &mut Cx<Self>, r: R, of: MenuOf) {
        let Some(g) = self.geom else { return };
        // The dock is centred on the bottom edge: the button on the screen.
        let (sx, sy, _, _) = self.screen_rect(g.w, g.h);
        let anchor = (sx.floor() + r.0, sy + r.1, r.2, r.3);
        if let Some(m) = self.menu.as_ref() {
            // A second right click on the same button closes its menu.
            let same = m.anchor == anchor;
            self.close_menu(cx);
            if same {
                return;
            }
        }
        let id = cx.create(LayerSpec {
            layer: Layer::Overlay,
            namespace: "lite-dock-menu",
            anchor: Anchor::all(),
            size: (0, 0),
            exclusive: -1,
            margin: (0, 0, 0, 0),
            keyboard: KeyboardInteractivity::Exclusive,
        });
        self.menu = Some(MenuSurface { id, menu: None, anchor, of });
    }

    fn close_menu(&mut self, cx: &mut Cx<Self>) {
        if let Some(m) = self.menu.take() {
            cx.destroy(m.id);
            self.menu_gone(cx);
        }
    }

    /// A menu closed: the dock may hide again after the usual delay.
    fn menu_gone(&mut self, cx: &mut Cx<Self>) {
        if !self.pointer_in {
            self.hide_at = Some(Instant::now() + Duration::from_secs_f32(n("dock.hide_delay")));
        }
        self.update(cx);
    }

    fn menu_pointer(&mut self, cx: &mut Cx<Self>, ev: Pointer) {
        let Some(ms) = self.menu.as_mut() else { return };
        let Some(m) = ms.menu.as_mut() else { return };
        let id = ms.id;
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let before = m.area();
                if m.pointer(&self.text, x, y) {
                    let after = m.area();
                    cx.mark_area(id, lite_ui::geom::union(before, after));
                }
            }
            Pointer::Press { x, y, .. } => match m.click(&self.text, x, y) {
                Click::Item(action) => {
                    let of = ms.of.clone();
                    self.close_menu(cx);
                    match of {
                        MenuOf::Ai => {
                            if let Some(ai) = self.ai.as_mut() {
                                ai.menu_action(action);
                            }
                        }
                        MenuOf::App(m) => self.app_menu_action(cx, &m, action),
                    }
                }
                Click::Inside => {
                    let a = m.area();
                    cx.mark_area(id, a);
                }
                Click::Outside => self.close_menu(cx),
            },
            _ => {}
        }
    }
}

impl App for Dock {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        // Menus are full-screen surfaces; the dock sits centered at the bottom,
        // lowered by its slide.
        let origin = match self.geom {
            Some(g) if self.menu.as_ref().is_none_or(|m| m.id != id) => {
                let slide = (g.h as f32 * self.slide.value()).round();
                (((self.output.0 as f32 - g.w as f32) / 2.0).floor(), self.output.1 as f32 - g.h as f32 + slide)
            }
            _ => (0.0, 0.0),
        };
        lite_ui::glass::set_origin(Some(origin));
        if let Some(ms) = self.menu.as_ref().filter(|m| m.id == id) {
            if let Some(m) = &ms.menu {
                m.paint(cv, &mut self.text);
            }
            return;
        }
        self.hits.clear();
        if !self.geom.is_some_and(|g| g.shown) {
            return; // hidden: a transparent strip that reveals the dock on hover
        }
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        let body = (PAD, PAD, w - 2.0 * PAD, h - 2.0 * PAD - MARGIN as f32);
        let t = lite_ui::theme::current();
        let radius = t.num("dock.radius");
        // An animation frame of the AI button repaints only its area: the background
        // there comes from a copy.
        let clip = cv.clip();
        let key = (lite_ui::theme::generation(), cv.width(), cv.height(), [clip.0, clip.1, clip.2, clip.3].map(|v| v as i32));
        let orb_frame = match (&self.ai, self.orb_rect) {
            (Some(ai), Some(r)) => lite_ui::geom::contains(lite_ui::geom::inflate(ai.orb.area(r), 1.0), clip),
            _ => false,
        };
        if orb_frame && self.under_orb.key == key && self.under_orb.px.len() == cv.data_mut().len() {
            cv.data_mut().copy_from_slice(&self.under_orb.px);
        } else {
            if t.flag("style.shadows") {
                // A smooth falloff from the darkness of four layers of
                // `dock.shadow` at the body's edge (the three stacked rings it
                // replaces, in all), and none under the (glass) body.
                let mut shade = lite_ui::color::fade(t.color("dock.shadow"), t.num("style.shadow_strength"));
                shade.set_alpha(1.0 - (1.0 - shade.alpha()).powi(4));
                lite_ui::canvas::soft_shadow(cv, (body.0, body.1, body.2, body.3, radius), PAD - 1.0, 3.0, shade);
            }
            // A ring, not a filled shape under the body: a glass body shows what is under it.
            lite_ui::canvas::fill_ring(cv, (body.0 - 1.0, body.1 - 1.0, body.2 + 2.0, body.3 + 2.0, radius + 1.0), (body.0, body.1, body.2, body.3, radius), t.color("dock.edge"));
            lite_ui::glass::fill(cv, lite_ui::glass::Kind::Dock, body, radius, t.color("dock.background"));
            if orb_frame {
                let px = cv.data_mut();
                self.under_orb.px.clear();
                self.under_orb.px.extend_from_slice(px);
                self.under_orb.key = key;
            }
        }
        let (hover, lift) = (t.num("dock.hover"), t.num("dock.lift"));

        let s = self.icon_size();
        let mut x = body.0 + 12.0;
        let y = body.1 + 9.0;
        // The AI button first, icon-sized and round.
        self.orb_rect = None;
        if let Some(ai) = self.ai.as_mut() {
            let r = (x.round(), y.round(), s.round(), s.round());
            ai.orb.resize(r.2, r.3, now_ms());
            ai.orb.paint(cv, r, now_ms());
            self.orb_rect = Some(r);
            x += s + 10.0;
        }
        let mut separator_done = false;
        for (i, item) in self.items.iter().enumerate() {
            if !item.pinned && !separator_done && i > 0 {
                fill_rect(cv, x - 6.0, y + 4.0, 1.0, s - 8.0, t.color("dock.separator"));
                separator_done = true;
            }
            let cell = (x - 5.0, y - 5.0, s + 10.0, s + 10.0);
            let hv = self.fx.get(i);
            if item.focused {
                widgets::highlight(cv, cell, 12.0, (hover * 1.75).min(1.0), 1.0);
            } else {
                widgets::highlight(cv, cell, 12.0, hover, hv);
            }
            let app = item.app.map(|a| &self.apps[a]);
            let name = app.map(|a| a.name.clone()).unwrap_or_else(|| item.app_id.rsplit('.').next().unwrap_or("?").to_string());
            // The hovered icon rises a little.
            app_icon(cv, &mut self.text, app, &name, x, (y - lift * hv).round(), s);
            if !item.windows.is_empty() {
                let dot = t.color(if item.focused { "dock.dot_focused" } else { "dock.dot" });
                let n = item.windows.len().min(3);
                for k in 0..n {
                    let dx = (k as f32 - (n as f32 - 1.0) / 2.0) * 6.0;
                    fill_circle(cv, x + s / 2.0 + dx, y + s + 7.0, 2.0, dot);
                }
            }
            self.hits.push((cell, i));
            x += s + 10.0;
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if self.menu.as_ref().is_some_and(|m| m.id == id) {
            return self.menu_pointer(cx, ev);
        }
        let at = |d: &Dock, x: f32, y: f32| d.hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| *i);
        match ev {
            Pointer::Enter { x, y } => {
                self.pointer_in = true;
                self.hide_at = None;
                self.update(cx);
                self.fx.hover(at(self, x, y));
            }
            Pointer::Motion { x, y } => {
                self.fx.hover(at(self, x, y));
            }
            Pointer::Leave => {
                self.pointer_in = false;
                self.fx.hover(None);
                self.hide_at = Some(Instant::now() + Duration::from_secs_f32(n("dock.hide_delay")));
            }
            Pointer::Press { button, x, y } => self.click(cx, button, x, y),
            Pointer::Release { button: BTN_LEFT, .. } => {
                let now = now_ms();
                let Some(ai) = self.ai.as_mut() else { return };
                if ai.orb.gestures.pressed() {
                    if let Some(g) = ai.orb.gestures.release(now) {
                        ai.gesture(g, now);
                    }
                    self.mark_orb(cx);
                }
            }
            _ => {}
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        let Some(ms) = self.menu.as_mut().filter(|m| m.id == id) else { return };
        // Built when the menu's surface is sized, never before.
        let entries = match &ms.of {
            MenuOf::Ai => self.ai.as_ref().map(ai::Ai::menu),
            MenuOf::App(m) => Some(m.entries()),
        };
        if let Some(entries) = entries {
            ms.menu = Some(ContextMenu::open(&self.text, entries, ms.anchor, (w as f32, h as f32)));
        }
        cx.mark(id);
    }

    /// The dock's output went away: sized and placed again on the one it got.
    fn reopened(&mut self, cx: &mut Cx<Self>, id: Id) {
        if self.id == Some(id) {
            self.geom = None;
            self.pointer_in = false;
            self.refresh_windows(cx);
        }
    }

    /// Another scale or resolution: the dock's place on the screen changed.
    fn screen_changed(&mut self, cx: &mut Cx<Self>) {
        self.refresh_windows(cx);
        if let Some(id) = self.id {
            cx.mark(id);
        }
    }

    fn closed(&mut self, cx: &mut Cx<Self>, id: Id) {
        if self.menu.as_ref().is_some_and(|m| m.id == id) {
            self.menu = None;
            self.menu_gone(cx);
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, key: Key) {
        if key.code == keys::code::ESC {
            self.close_menu(cx);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        if let Some(ai) = self.ai.as_mut() {
            ai.orb.sync_theme();
        }
        cx.mark_all();
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if let Some(rest) = msg.strip_prefix("ai ") {
            if let Some(ai) = self.ai.as_mut() {
                if ai.message(rest, now_ms()) == ai::Change::Look {
                    self.mark_orb(cx);
                }
            }
            return;
        }
        if msg == "reload" {
            self.settings = Settings::load();
            self.apps = apps::load(i18n::language());
            // lite-chat installed or removed since.
            if ai::chat_installed() != self.ai.is_some() {
                self.ai = ai::chat_installed().then(ai::Ai::new);
            }
            self.geom = None; // the size may have changed
            self.rebuild(cx);
            if let Some(id) = self.id {
                cx.mark(id);
            }
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if self.hide_at.is_some_and(|t| Instant::now() >= t) {
            self.hide_at = None;
            self.update(cx);
        }
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        if let Some(id) = self.id {
            for i in running {
                if let Some(&(r, _)) = self.hits.iter().find(|(_, x)| *x == i) {
                    cx.mark_area(id, lite_ui::geom::inflate(r, 4.0));
                }
            }
        }
        self.slide_to_place(cx);
        // The AI button: its gestures, the error timeout, the dots' next frame.
        let now = now_ms();
        let shown = self.shown();
        if !self.synced && self.ai.is_some() {
            // A dock (re)started next to a running chat: ask for its state.
            self.synced = true;
            bus::send(bus::CHAT, "ai sync");
        }
        if let Some(ai) = self.ai.as_mut() {
            if let Some(g) = ai.orb.gestures.poll(now) {
                ai.gesture(g, now);
            }
            if ai.orb.tick(now) && shown {
                self.mark_orb(cx);
            }
        }
    }

    fn animating(&self, id: Id) -> bool {
        let orb = self.id == Some(id) && self.shown() && self.ai.as_ref().is_some_and(|a| a.orb.animating());
        self.fx_running || self.slide.running() || orb
    }

    fn wake_in(&self) -> Option<Duration> {
        let hide = self.hide_at.map(|t| t.saturating_duration_since(Instant::now()) + Duration::from_millis(5));
        let now = now_ms();
        let orb = self.ai.as_ref().and_then(|a| {
            // Hidden, the dots wait: only the gestures and the error timeout run.
            let at = if self.shown() { a.orb.deadline(now) } else { a.orb.gestures.deadline() };
            at.map(|t| Duration::from_micros(((t - now).max(0.0) * 1000.0) as u64 + 500))
        });
        match (hide, orb) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.ipc.iter().map(|i| i.events.as_fd()).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        let (any, alive) = self.ipc.as_mut().map(|i| i.drain_events()).unwrap_or((false, false));
        if !alive {
            self.ipc = None;
        }
        if any {
            self.refresh_windows(cx);
        }
    }
}

fn main() {
    // The shell theme keys and built-in themes, before anything draws.
    lite_core::theme::init();
    i18n::load("lite-dock", include_str!("../i18n/en.json"));
    // The app menu's strings: LiteAura's keys, built into lite-ui.
    lite_ui::chrome::load_strings();
    if app::command_line(bus::DOCK, &["reload"]) {
        app::run(bus::DOCK, |cx: &mut Cx<Dock>| {
            let mut dock = Dock {
                text: Text::new(),
                settings: Settings::load(),
                apps: apps::load(i18n::language()),
                ipc: sway::Ipc::connect(),
                windows: Vec::new(),
                output: (1024, 600),
                items: Vec::new(),
                hits: Vec::new(),
                fx: Fades::default(),
                fx_running: false,
                id: None,
                geom: None,
                pointer_in: false,
                hide_at: None,
                slide: Anim::new(0.0),
                up: true,
                margin: 0,
                ai: ai::chat_installed().then(ai::Ai::new),
                orb_rect: None,
                menu: None,
                synced: false,
                under_orb: Backdrop::default(),
            };
            dock.refresh_windows(cx);
            dock
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(m: &AppMenu) -> Vec<u32> {
        m.entries()
            .iter()
            .filter_map(|e| match e {
                Entry::Item(it) => Some(it.id),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn app_menu_rows_follow_the_windows() {
        let mut m = AppMenu { name: "Notes".into(), app: Some(0), pinnable: true, pinned: true, windows: Vec::new(), fullscreen: false };
        assert_eq!(ids(&m), [app_id::OPEN, app_id::PIN]);
        m.windows = vec![7];
        assert_eq!(ids(&m), [app_id::NEW_WINDOW, app_id::PIN, app_id::FULLSCREEN, app_id::CLOSE]);
        m.windows = vec![7, 9];
        m.pinnable = false;
        assert_eq!(ids(&m), [app_id::NEW_WINDOW, app_id::FULLSCREEN, app_id::CLOSE, app_id::CLOSE_ALL]);
        let full = m.entries().into_iter().find_map(|e| match e {
            Entry::Item(it) if it.id == app_id::FULLSCREEN => Some(it.checked),
            _ => None,
        });
        assert_eq!(full, Some(false));
    }
}
