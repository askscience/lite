//! lite-dock: pinned and running apps at the bottom of the screen.
//!
//! Pinned apps come first (in the user's order), then running apps that are not
//! pinned. Left click opens the app, or focuses it, or goes to its next window; middle
//! click opens a new one; right click pins or unpins it.
//!
//! With intellihide the dock slides away while a window covers it and comes back when
//! the pointer touches the bottom edge. It slides by its layer margin, so the
//! compositor moves the picture and nothing is repainted. Hidden, it is a transparent
//! strip along the whole bottom edge.
//!
//! Message: `reload` (settings or installed apps changed).

use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

use lite_core::apps::{self, App as DesktopApp};
use lite_core::settings::DOCK_SIZES;
use lite_core::theme::{app_icon, n};
use lite_core::{bus, sway, Lang, Settings};
use lite_ui::anim::{self, Anim, Ease, Fades};
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, BTN_MIDDLE, BTN_RIGHT};
use lite_ui::canvas::{fill_circle, fill_rect, fill_rrect};
use lite_ui::{inside, overlaps, widgets, Canvas, Text, R};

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
    lang: Lang,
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
        if !self.settings.dock || self.items.is_empty() {
            if let Some(id) = self.id.take() {
                cx.destroy(id);
            }
            self.geom = None;
            return;
        }
        let s = self.icon_size();
        let n = self.items.len() as f32;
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
        let holding = self.pointer_in || self.hide_at.is_some_and(|t| Instant::now() < t);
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
                let id = cx.create(LayerSpec {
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
        let Some(&(_, i)) = self.hits.iter().find(|(r, _)| inside(*r, x, y)) else { return };
        let item = &self.items[i];
        match button {
            BTN_RIGHT => {
                // Pin or unpin. A running app without a desktop entry cannot be pinned.
                if let Some(a) = item.app {
                    let id = self.apps[a].id.clone();
                    self.settings.toggle_pin(&id);
                    self.settings.save();
                    bus::settings_changed();
                    self.rebuild(cx);
                }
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

impl App for Dock {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.hits.clear();
        if !self.geom.is_some_and(|g| g.shown) {
            return; // hidden: a transparent strip that reveals the dock on hover
        }
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        let body = (PAD, PAD, w - 2.0 * PAD, h - 2.0 * PAD - MARGIN as f32);
        let t = lite_ui::theme::current();
        let radius = t.num("dock.radius");
        if t.flag("style.shadows") {
            let shade = lite_ui::color::fade(t.color("dock.shadow"), t.num("style.shadow_strength"));
            for i in 1..=3 {
                let d = i as f32 * 2.0;
                fill_rrect(cv, body.0 - d, body.1 - d + 3.0, body.2 + 2.0 * d, body.3 + 2.0 * d, radius + d, shade);
            }
        }
        fill_rrect(cv, body.0 - 1.0, body.1 - 1.0, body.2 + 2.0, body.3 + 2.0, radius + 1.0, t.color("dock.edge"));
        fill_rrect(cv, body.0, body.1, body.2, body.3, radius, t.color("dock.background"));
        let (hover, lift) = (t.num("dock.hover"), t.num("dock.lift"));

        let s = self.icon_size();
        let mut x = body.0 + 12.0;
        let y = body.1 + 9.0;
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

    fn pointer(&mut self, cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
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
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if msg == "reload" {
            self.settings = Settings::load();
            self.apps = apps::load(self.lang.code());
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
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running || self.slide.running()
    }

    fn wake_in(&self) -> Option<Duration> {
        self.hide_at.map(|t| t.saturating_duration_since(Instant::now()) + Duration::from_millis(5))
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
    if app::command_line(bus::DOCK, &["reload"]) {
        app::run(bus::DOCK, |cx: &mut Cx<Dock>| {
            let lang = Lang::from_env();
            let mut dock = Dock {
                text: Text::new(),
                lang,
                settings: Settings::load(),
                apps: apps::load(lang.code()),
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
            };
            dock.refresh_windows(cx);
            dock
        });
    }
}
