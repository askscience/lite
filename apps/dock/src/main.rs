//! lite-dock: pinned and running apps at the bottom of the screen.
//!
//! One strip in the tone of the window in use ([`lite_ui::tone`]), with bare icons.
//! From the left: the assistant (when lite-chat is installed), a field of dots melting
//! into the strip ([`ai`], lite-ui's `assistant`); the pinned apps in the person's
//! order, then the running ones that are not pinned; what plays ([`now`]). The app in
//! use says its name, the other open ones have a dot. Where each part is: [`strip`].
//!
//! Left click opens the app, or focuses it, or goes to its next window; middle click
//! opens a new one; a pinned app is dragged to another place; right click opens the
//! app's menu, with a picture of its window ([`shot`]), whose window rows go through
//! sway.
//!
//! In plain greys (`style.content_color` grey, [`tint::grey`]) the same strip leaves out
//! what costs: the ground is one opaque color with a small shadow, the cover a small
//! square, and the dots rest until something happens.
//!
//! With intellihide the dock slides away while a window covers it and comes back when
//! the pointer touches the bottom edge. It slides by its layer margin, so the
//! compositor moves the picture and nothing is repainted. Hidden, it is a transparent
//! strip along the whole bottom edge.
//!
//! At rest only the field moves, a few times a second, and only its rectangle is
//! painted; hidden, under a full-screen window, on a screen that is off or with reduced
//! motion nothing runs.
//!
//! Messages: `reload` (settings or installed apps changed); `ai ...` from
//! lite-chat; `player ...` from lite-music-player; `tone is ...` from the window in use
//! (docs/messages.md); `media`, `cover` and `shot` from its own threads.

mod now;
mod shot;
mod strip;

use std::cell::RefCell;
use std::os::fd::{AsFd, BorrowedFd};
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use lite_core::apps::{self, App as DesktopApp};
use lite_core::settings::DOCK_SIZES;
use lite_core::theme::n;
use lite_core::{ai, bus, sway, Settings};
use lite_ui::anim::{self, Anim, Ease, Fades};
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use lite_ui::assistant::{self, now_ms};
use lite_ui::button::{IconButton, play_solid};
use lite_ui::canvas::{fill_circle, fill_ring, fill_rrect, soft_shadow};
use lite_ui::color::{fade, mix_ok};
use lite_ui::i18n;
use lite_ui::image::{blend_faded, blend_scaled};
use lite_ui::menu::{Click, ContextMenu, Entry, Item as MenuItem, Picture};
use lite_ui::text::baseline;
use lite_ui::tiny_skia::{Color, Pixmap, PixmapPaint};
use lite_ui::{geom, icon, inside, keys, overlaps, theme, tint, tone, widgets, Canvas, Key, Text, Tint, Weight, R};

use strip::{Content, Places, Strip};

/// Room above the strip for the names, and at its sides for the shadow.
const HEAD: f32 = 40.0;
const SIDE: f32 = 36.0;
/// The strip's shadow: how far it reaches, how far down it falls, how dark it is.
const SHADOW: (f32, f32, f32) = (36.0, 14.0, 0.2);
const PLAIN_SHADOW: (f32, f32, f32) = (10.0, 2.0, 0.35);
/// How far from the strip a window still covers it, and stays off it.
const CLEAR: f32 = 8.0;
/// Movements: an app's name, an icon under the pointer and what appears there, the
/// colors of another window.
const NAME_TIME: Duration = Duration::from_millis(280);
const HOVER_TIME: Duration = Duration::from_millis(160);
const TONE_TIME: Duration = Duration::from_millis(350);
/// On a machine with two cores or fewer they take 30 steps a second: a little less than two
/// frames of a 60 Hz screen, so that a step is on the second one.
const SLOW_STEP: Duration = Duration::from_millis(28);
/// How much larger an icon under the pointer is, and how clear the others are.
const GROWN: f32 = 1.16;
const CALM: f32 = 0.78;
/// Texts: a name, a label, the title and the artist.
const NAME: f32 = 14.5;
const LABEL: f32 = 12.5;
const TITLE: f32 = 13.5;
const ARTIST: f32 = 12.0;
/// The artist stands on a line of this size.
const ARTIST_LINE: f32 = 14.0;
/// A press that moves this far drags.
const DRAG: f32 = 6.0;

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

/// What is under the pointer.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Assistant,
    App(usize),
    Pause,
    /// The rest of what plays.
    Now,
}

/// The strip's colors in one tone.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Skin {
    ground: Color,
    /// The names over the strip.
    label: Color,
    edge: Color,
    text: Color,
    muted: Color,
    accent: Color,
    dot: Color,
}

impl Skin {
    fn of(tint: Option<Tint>) -> Skin {
        let _worn = theme::wear(tint);
        let t = theme::current();
        let c = |k: &str| t.color(k);
        // Without blur a ground that lets something through only looks dirty.
        let plain = tint::grey() && !theme::base().sets("dock.background");
        Skin { ground: c(if plain { "palette.tone" } else { "dock.background" }), label: c("palette.tone"), edge: c("dock.edge"), text: c("palette.text"), muted: c("palette.muted"), accent: t.accent_ink(), dot: c("dock.dot") }
    }

    /// On the way from `a` to `b`, `t` of [`TONE_TIME`] gone: the text is there first.
    fn mix(a: &Skin, b: &Skin, t: f32) -> Skin {
        if t >= 1.0 {
            return *b;
        }
        let (g, i) = (Ease::OutCubic.apply(t), Ease::OutCubic.apply(t * 1.4));
        Skin {
            ground: mix_ok(a.ground, b.ground, g),
            label: mix_ok(a.label, b.label, g),
            edge: mix_ok(a.edge, b.edge, g),
            text: mix_ok(a.text, b.text, i),
            muted: mix_ok(a.muted, b.muted, i),
            accent: mix_ok(a.accent, b.accent, i),
            dot: mix_ok(a.dot, b.dot, i),
        }
    }
}

/// The name of an app opening or closing beside its icon.
struct Name {
    app_id: String,
    open: Anim,
}

/// A pinned app being dragged.
struct Drag {
    /// The press: which app and where.
    app_id: String,
    from: f32,
    x: f32,
    /// It moved far enough to be one.
    moving: bool,
}

struct Dock {
    text: Text,
    settings: Settings,
    apps: Vec<DesktopApp>,
    ipc: Option<sway::Ipc>,
    windows: Vec<sway::Win>,
    output: (u32, u32),
    items: Vec<Item>,
    /// One for each item.
    names: Vec<Name>,
    fx: Fades<Hit>,
    /// Frames are wanted.
    fx_running: bool,
    /// A name or the colors move, and the last frame of that is still to come.
    moving: bool,
    id: Option<Id>,
    geom: Option<Geom>,
    strip: Strip,
    /// The part of the surface that takes the pointer, as last told.
    region: Option<R>,
    pointer: Option<(f32, f32)>,
    hide_at: Option<Instant>,
    /// 0 shown, 1 hidden below the screen edge.
    slide: Anim,
    up: bool,
    /// Its surface is over a full screen window.
    over: bool,
    margin: i32,
    /// The tone of the window in use.
    tone: tone::Follower,
    /// The colors before the last change and now, and how far between them.
    skins: (Skin, Skin),
    turn: Anim,
    /// The assistant (None without lite-chat).
    ai: Option<ai::Ai>,
    now: now::Now,
    drag: Option<Drag>,
    /// An open right-click menu, the assistant's or an app's.
    menu: Option<MenuSurface>,
    /// The others were asked what they do (once the dock's socket listens for the answer).
    synced: bool,
    /// The last step of the field is not on the screen yet: no other is due.
    field_waits: bool,
    /// The ground as painted last, kept for the frames in which it does not change: a copy
    /// is much cheaper than the shadow and the strip on every one. Under the field alone,
    /// or while the pointer is on the dock all of it.
    under: Backdrop,
    /// Where everything is, while nothing moves ([`Dock::here`]).
    place: RefCell<Option<Rc<(R, Places)>>>,
    /// The last frame of a movement: when, what moved in it, and when the next is due.
    step: Option<Instant>,
    stepped: Vec<Hit>,
    next: Option<Instant>,
    /// The names over the strip that show now, painted once: they come and go as pictures.
    labels: Vec<Label>,
}

/// The name of an app over the strip, whole.
struct Label {
    name: String,
    skin: Skin,
    theme: u64,
    scale: f32,
    picture: Pixmap,
}

/// The painted ground of an area, valid for one strip, colors, theme and surface.
#[derive(Default)]
struct Backdrop {
    key: Option<GroundKey>,
    /// Its corner on the surface, in device pixels.
    at: (u32, u32),
    px: Option<Pixmap>,
}

/// The strip, its colors, the theme's generation, the surface's size and scale.
type GroundKey = (R, Skin, u64, (u32, u32), f32);

impl Backdrop {
    /// Copies the part under `cv` into it. False when it is not here.
    fn lay(&self, cv: &mut Canvas, key: &GroundKey) -> bool {
        let Some(px) = self.px.as_ref().filter(|_| self.key.as_ref() == Some(key)) else { return false };
        let (ox, oy) = cv.origin();
        let (w, h) = (cv.raw_width(), cv.raw_height());
        let (Some(x), Some(y)) = ((ox as u32).checked_sub(self.at.0), (oy as u32).checked_sub(self.at.1)) else { return false };
        if x + w > px.width() || y + h > px.height() {
            return false;
        }
        let (row, from) = (w as usize * 4, px.width() as usize * 4);
        for (i, line) in cv.data_mut().chunks_exact_mut(row).enumerate() {
            let at = (y as usize + i) * from + x as usize * 4;
            line.copy_from_slice(&px.data()[at..at + row]);
        }
        true
    }
}

/// A right-click menu (the assistant's or an app's), on its own overlay surface
/// (the dock's is too small to hold it); a click outside the menu closes it.
struct MenuSurface {
    id: Id,
    menu: Option<ContextMenu>,
    /// The button on the screen, to place the menu next to it.
    anchor: R,
    of: MenuOf,
    /// The app whose tone the menu wears, when it is not the window in use.
    asked: Option<String>,
    /// The picture of its window, on its way.
    shot: Option<Receiver<Pixmap>>,
}

/// Whose menu is open.
#[derive(Clone, Debug)]
enum MenuOf {
    Ai,
    /// An app of the dock, as it was when the menu opened.
    App(AppMenu),
}

/// What an app's menu acts on: its desktop entry and its windows.
#[derive(Clone, Debug, Default)]
struct AppMenu {
    name: String,
    app: Option<usize>,
    pinnable: bool,
    pinned: bool,
    /// Its windows (sway container ids), the focused one first.
    windows: Vec<i64>,
    /// The first window is full screen.
    fullscreen: bool,
    /// Its icon, for a window without a picture.
    icon: Option<Rc<Pixmap>>,
}

/// The app menu's rows (the assistant's are in `ai`).
mod app_id {
    pub const OPEN: u32 = 101;
    pub const NEW_WINDOW: u32 = 102;
    pub const PIN: u32 = 103;
    pub const FULLSCREEN: u32 = 104;
    pub const CLOSE: u32 = 105;
    pub const CLOSE_ALL: u32 = 106;
}

impl AppMenu {
    /// The window rows act on the focused (or first) window of the app.
    fn entries(&self) -> Vec<Entry> {
        use lite_ui::i18n::t;
        let mut v = vec![if self.windows.is_empty() {
            Entry::Heading(self.name.clone())
        } else {
            // Its picture comes a moment later.
            let close = MenuItem::new(app_id::CLOSE, t("touchbar.closeWindow"), "ui/close");
            Entry::Picture(Picture { title: self.name.clone(), picture: self.icon.clone(), close: Some(close) })
        }];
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
    /// How large the person wants the strip (1: the middle size).
    fn size(&self) -> f32 {
        DOCK_SIZES[self.settings.dock_size.min(2)] / DOCK_SIZES[1]
    }

    fn name_of(&self, item: &Item) -> String {
        match item.app {
            Some(a) => self.apps[a].name.clone(),
            None => item.app_id.rsplit('.').next().unwrap_or("?").to_string(),
        }
    }

    fn refresh_windows(&mut self, cx: &mut Cx<Self>) {
        if let Some(ipc) = self.ipc.as_mut() {
            self.windows = ipc.windows();
            if let Some(size) = ipc.output_size() {
                self.output = size;
            }
        }
        let focus = self.windows.iter().find(|w| w.focused).map(|w| w.app_id.clone());
        if self.tone.focus(focus.as_deref()) {
            self.retone();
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
        if changed || self.names.len() != self.items.len() {
            self.open_names();
        }
        self.update(cx);
        if changed {
            if let Some(id) = self.id {
                cx.mark(id);
            }
        }
    }

    /// Opens the name of the app in use and closes the others, each from where it is.
    fn open_names(&mut self) {
        self.place.take();
        let mut old = std::mem::take(&mut self.names);
        let first = self.id.is_none();
        self.names = self
            .items
            .iter()
            .map(|it| {
                let mut n = match old.iter().position(|n| n.app_id == it.app_id) {
                    Some(i) => old.swap_remove(i),
                    None => Name { app_id: it.app_id.clone(), open: Anim::new(0.0) },
                };
                let to = if it.focused { 1.0 } else { 0.0 };
                if first {
                    n.open.set(to);
                } else {
                    n.open.to(to, NAME_TIME, Ease::Glide);
                }
                n
            })
            .collect();
    }

    /// The window in use has another tone: the colors go over to it.
    fn retone(&mut self) {
        let new = Skin::of(self.tone.tint());
        if new != self.skins.1 {
            self.skins = (self.skin(), new);
            self.turn.set(0.0);
            self.turn.to(1.0, TONE_TIME, Ease::Linear);
        }
    }

    fn skin(&self) -> Skin {
        Skin::mix(&self.skins.0, &self.skins.1, self.turn.value())
    }

    /// What the strip has to hold.
    fn content(&self) -> Content {
        let name = self.items.iter().filter(|i| !i.windows.is_empty()).map(|i| self.text.width(&self.name_of(i), NAME, Weight::Bold)).fold(0.0, f32::max);
        let music = self.now.track().map(|t| strip::Music {
            title: self.text.width(&t.title, TITLE, Weight::Bold).max(self.text.width(&t.artist, ARTIST, Weight::Regular)).ceil(),
            cover: self.now.has_cover(),
        });
        Content { assistant: self.ai.is_some(), apps: self.items.len(), name, music, plain: tint::grey() }
    }

    /// What each app's name adds to the strip, as open as `open` says.
    fn widths(&self, open: impl Fn(usize) -> f32) -> Vec<f32> {
        let k = self.strip.k;
        (0..self.items.len())
            .map(|i| match open(i) {
                0.0 => 0.0,
                o => self.strip.name(o, self.text.width(&self.name_of(&self.items[i]), NAME * k, Weight::Bold)),
            })
            .collect()
    }

    /// The strip on a surface `w` wide, with the names as they are now or (`end`) as
    /// they will be. On whole device pixels.
    fn body(&self, w: f32, scale: f32, end: bool) -> (R, Places) {
        let p = self.strip.places(&self.widths(|i| self.names.get(i).map_or(0.0, |n| if end { n.open.target() } else { n.open.value() })));
        let snap = |v: f32| (v * scale).round() / scale;
        ((snap((w - p.width) / 2.0), HEAD, snap(p.width), snap(strip::HEIGHT * self.strip.k)), p)
    }

    /// The same on the dock's surface as it is.
    fn here(&self) -> Rc<(R, Places)> {
        if let Some(p) = self.place.borrow().as_ref() {
            return p.clone();
        }
        let p = Rc::new(self.body(self.geom.map_or(0.0, |g| g.w as f32), 1.0, false));
        if !self.names.iter().any(|n| n.open.running()) {
            *self.place.borrow_mut() = Some(p.clone());
        }
        p
    }

    /// Where the dock's surface is on the screen.
    fn screen_rect(&self, w: u32, h: u32) -> R {
        let (sw, sh) = self.output;
        (((sw as f32 - w as f32) / 2.0).floor(), sh as f32 - h as f32, w as f32, h as f32)
    }

    /// Creates, sizes, shows or hides the dock to match settings, items and windows.
    fn update(&mut self, cx: &mut Cx<Self>) {
        if !self.settings.dock || (self.items.is_empty() && self.ai.is_none() && self.now.track().is_none()) {
            if let Some(id) = self.id.take() {
                cx.destroy(id);
            }
            self.geom = None;
            self.region = None;
            return;
        }
        let content = self.content();
        let chatting = self.ai.as_ref().is_some_and(|a| a.open);
        let screen = self.output.0 as f32;
        self.strip = Strip::fit(&content, self.size(), screen, !chatting);
        self.place.take();
        let k = self.strip.k;
        // Room for one name opening while another closes, so the surface keeps its size.
        let w = (self.strip.widest(&content) + strip::NAME_MAX / 2.0 * k + 2.0 * SIDE).ceil() as u32;
        let w = (w + (w ^ self.output.0) % 2).min(self.output.0);
        let h = (HEAD + strip::HEIGHT * k + strip::BOTTOM).ceil() as u32;
        let (body, _) = self.body(w as f32, 1.0, true);

        // sway draws a full screen window above the top layer: the dock waits on the
        // overlay one then, away until the pointer is at the edge.
        let full_screen = self.windows.iter().any(|w| w.visible && w.fullscreen);
        if full_screen != self.over {
            self.over = full_screen;
            if let Some(id) = self.id.take() {
                cx.destroy(id);
                self.geom = None;
                self.region = None;
            }
        }
        let covered = full_screen || self.settings.intellihide && {
            let s = self.screen_rect(w, h);
            let r = (s.0 + body.0 - CLEAR, s.1 + body.1 - CLEAR, body.2 + 2.0 * CLEAR, s.3 - body.1 + CLEAR);
            self.windows.iter().any(|win| {
                win.visible
                    && overlaps(r, (win.rect.0 as f32, win.rect.1 as f32, win.rect.2 as f32, win.rect.3 as f32))
            })
        };
        // An open menu holds the dock up, as the pointer on it does.
        let holding = self.pointer.is_some() || self.menu.is_some() || self.hide_at.is_some_and(|t| Instant::now() < t);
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
        let exclusive = if self.settings.intellihide { 0 } else { (strip::HEIGHT * k + strip::BOTTOM + CLEAR).ceil() as i32 };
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
                self.region = None;
                let id = cx.create_kept(LayerSpec {
                    layer: if full_screen { Layer::Overlay } else { Layer::Top },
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
        // Only the strip takes the pointer (and the edge under it): not the room above
        // it for the names, nor the shadow at its sides. Hidden, all of it does.
        let region = if geom.shown { (body.0, body.1, body.2, h as f32 - body.1) } else { (0.0, 0.0, geom.w as f32, geom.h as f32) };
        let moved = self.region != Some(region);
        if moved {
            self.region = Some(region);
            cx.set_input_region(id, Some(region));
            // Compositors with ext-background-effect blur exactly the strip.
            let radius = theme::current().num("dock.radius") * k;
            lite_ui::glass::set_region(cx, id, &if geom.shown { vec![(body, radius)] } else { Vec::new() });
        }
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
            self.place.take();
            cx.mark(id);
        } else if moved {
            cx.mark(id);
        }
        if self.strip.cover {
            let s = cx.win(id).map_or(1.0, |d| d.ui.scale());
            let dev = |v: f32| (v * k * s).round().max(1.0) as u32;
            if content.plain {
                self.now.want((dev(strip::PLAIN_COVER), dev(strip::PLAIN_COVER)), dev(strip::PLAIN_COVER_RADIUS), false);
            } else {
                self.now.want((dev(strip::COVER), dev(strip::HEIGHT)), dev(theme::current().num("dock.radius")), true);
            }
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

    // ---------- the pointer ----------

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if !self.shown() {
            return None;
        }
        let place = self.here();
        let (b, p) = &*place;
        let at = |r: R| inside((r.0 + b.0, r.1 + b.1, r.2, r.3 + strip::BOTTOM), x, y);
        if self.ai.is_some() && at(p.assistant) {
            Some(Hit::Assistant)
        } else if let Some(i) = p.apps.iter().position(|r| at(*r)) {
            Some(Hit::App(i))
        } else if self.now.track().is_some() && at(p.now) {
            // All of the strip's end by the button is the button's: it is small.
            let from = p.button.0 - 14.0 * self.strip.k;
            Some(if at((from, 0.0, p.now.0 + p.now.2 - from, p.now.3)) { Hit::Pause } else { Hit::Now })
        } else {
            None
        }
    }

    fn hover(&mut self, to: Option<Hit>) {
        self.fx.hover(to);
        if let Some(ai) = self.ai.as_mut() {
            ai.face.set_hover(to == Some(Hit::Assistant));
        }
    }

    fn press(&mut self, cx: &mut Cx<Self>, button: u32, x: f32, y: f32) {
        let Some(hit) = self.hit(x, y) else { return };
        match (hit, button) {
            (Hit::Assistant, BTN_LEFT) => {
                if let Some(ai) = self.ai.as_mut() {
                    ai.face.gestures.press(now_ms());
                }
            }
            (Hit::Assistant, BTN_RIGHT) => {
                let place = self.here();
                let (b, p) = &*place;
                self.open_menu_at(cx, (b.0, b.1, p.assistant.2, b.3), MenuOf::Ai);
            }
            (Hit::App(i), BTN_LEFT) => {
                // Opened by the release: until then it may be dragged.
                self.drag = Some(Drag { app_id: self.items[i].app_id.clone(), from: x, x, moving: false });
            }
            (Hit::App(i), BTN_RIGHT) => self.open_app_menu(cx, i),
            (Hit::App(i), BTN_MIDDLE) => {
                if let Some(a) = self.items[i].app {
                    apps::launch(&self.apps[a]);
                }
            }
            (Hit::Pause, BTN_LEFT) => {
                self.now.toggle();
                self.played(cx);
            }
            (Hit::Now, BTN_LEFT) => self.now.open(),
            _ => {}
        }
    }

    /// The pointer moved to `x` with an app held.
    fn drag_to(&mut self, cx: &mut Cx<Self>, x: f32) {
        let Some(d) = self.drag.as_mut() else { return };
        d.x = x;
        let Some(i) = self.items.iter().position(|it| it.app_id == d.app_id) else { return };
        if !d.moving {
            // Only a pinned app has a place of its own.
            d.moving = self.items[i].pinned && (x - d.from).abs() > DRAG;
            if !d.moving {
                return;
            }
        }
        let place = self.here();
        let (b, p) = &*place;
        let middles: Vec<f32> = self.items.iter().take_while(|it| it.pinned).zip(&p.apps).map(|(_, r)| b.0 + r.0 + r.2 / 2.0).collect();
        let to = strip::drop_at(&middles, i, x);
        if to != i {
            let other = self.items[to].app_id.clone();
            strip::reorder(&mut self.settings.pinned, &self.items[i].app_id, &other);
            let it = self.items.remove(i);
            self.items.insert(to, it);
            let n = self.names.remove(i);
            self.names.insert(to, n);
            self.place.take();
        }
        if let Some(id) = self.id {
            cx.mark(id);
        }
    }

    /// The held app was let go: it stays where it is, or opens.
    fn drop_app(&mut self, cx: &mut Cx<Self>) {
        let Some(d) = self.drag.take() else { return };
        if !d.moving {
            if let Some(i) = self.items.iter().position(|it| it.app_id == d.app_id) {
                self.open_app(i);
            }
            return;
        }
        self.settings.save();
        bus::settings_changed();
        if let Some(id) = self.id {
            cx.mark(id);
        }
    }

    /// Opens item `i`, or focuses it; when it already has the focus, goes to its next
    /// window.
    fn open_app(&mut self, i: usize) {
        let item = &self.items[i];
        if item.windows.is_empty() {
            if let Some(a) = item.app {
                apps::launch(&self.apps[a]);
            }
            return;
        }
        let wins = &item.windows;
        let focused = self.windows.iter().find(|w| w.focused).and_then(|w| wins.iter().position(|id| *id == w.id));
        let target = wins[focused.map_or(0, |k| (k + 1) % wins.len())];
        if let Some(ipc) = self.ipc.as_mut() {
            ipc.command(&format!("[con_id={target}] focus"));
        }
    }

    /// What plays changed: the strip is as wide as it needs to be.
    fn played(&mut self, cx: &mut Cx<Self>) {
        self.now.refresh();
        self.update(cx);
        if let Some(id) = self.id {
            cx.mark(id);
        }
    }

    // ---------- movements ----------

    /// Marks what a name on its way, the colors of another window or the pointer changed
    /// since the last frame: once for every frame that is shown, however often the pointer
    /// reports, and once more when the movement is over.
    fn step_movements(&mut self, cx: &mut Cx<Self>) {
        let running = self.fx.running();
        let moves = self.turn.running() || self.names.iter().any(|n| n.open.running());
        self.next = None;
        let Some(id) = self.id.filter(|_| self.shown()) else {
            (self.moving, self.fx_running) = (moves, false);
            self.stepped.clear();
            return;
        };
        let pending = cx.win(id).is_some_and(|d| d.ui.frame_pending());
        if moves || self.moving || !running.is_empty() || !self.stepped.is_empty() {
            let slow = lite_ui::machine::is_slow();
            let now = Instant::now();
            let next = self.step.filter(|_| slow).map_or(now, |t| t + SLOW_STEP);
            if pending {
                self.moving |= moves;
            } else if next > now {
                self.moving |= moves;
                self.next = Some(next);
            } else {
                if moves || self.moving {
                    cx.mark(id);
                } else {
                    let place = self.here();
                    self.mark_apps(cx, id, &place, &running);
                }
                self.moving = moves;
                self.stepped.clone_from(&running);
                self.step = Some(now);
                self.next = (slow && (moves || !running.is_empty())).then_some(now + SLOW_STEP);
            }
        }
        // The last frame of a movement comes when the screen shows frames again.
        self.fx_running = moves || !running.is_empty() || (!pending && (self.moving || !self.stepped.is_empty()));
        if !self.fx_running && self.labels.len() > 1 {
            self.labels.clear();
        }
    }

    /// Marks the icons and the names over them of `running` and of the last frame.
    fn mark_apps(&self, cx: &mut Cx<Self>, id: Id, (b, p): &(R, Places), running: &[Hit]) {
        let wide = self.geom.map_or(0.0, |g| g.w as f32);
        for h in running.iter().chain(self.stepped.iter().filter(|h| !running.contains(h))) {
            if *h == Hit::Pause {
                let r = p.button;
                cx.mark_area(id, geom::inflate((b.0 + r.0, b.1 + r.1, r.2, r.3), 2.0));
            }
            let Hit::App(i) = *h else { continue };
            let (Some(r), Some(item)) = (p.apps.get(i), self.items.get(i)) else { continue };
            let cell = (b.0 + r.0, b.1, r.2, b.3);
            cx.mark_area(id, self.icon_rect(cell));
            if !item.focused {
                let l = self.label_rect(&self.name_of(item), cell, wide);
                cx.mark_area(id, (l.0 - 1.0, l.1 - 1.0, l.2 + 2.0, l.3 + 6.0));
            }
        }
    }

    // ---------- the assistant's field ----------

    /// Where the dots are.
    fn field_rect(&self, body: R) -> R {
        let reach = self.ai.as_ref().map_or(assistant::REACH, |a| a.face.reach());
        (body.0, body.1, self.strip.assistant.min(reach * self.strip.k), body.3)
    }

    fn shown(&self) -> bool {
        self.id.is_some() && self.geom.is_some_and(|g| g.shown)
    }

    /// Whether anybody can see the dots move.
    fn field_on(&self) -> bool {
        self.ai.is_some() && self.shown() && !self.windows.iter().any(|w| w.visible && w.fullscreen)
    }

    /// The field's next step, when it is time and the last one was shown.
    fn step_field(&mut self, cx: &mut Cx<Self>, now: f64) {
        let on = self.field_on();
        let place = self.here();
        let rect = self.field_rect(place.0);
        let (Some(ai), Some(id)) = (self.ai.as_mut(), self.id) else { return };
        if !on {
            self.field_waits = false;
            ai.face.expire(now);
            return;
        }
        // On a screen that is off nothing is ever shown: no step, no timer.
        self.field_waits = cx.win(id).is_some_and(|d| d.ui.frame_pending());
        if !self.field_waits && ai.face.tick(now) {
            cx.mark_area(id, rect);
            if let Some(d) = cx.win(id) {
                d.ui.pace(true);
            }
        }
    }

    // ---------- menus ----------

    /// Opens the right-click menu of dock item `i`.
    fn open_app_menu(&mut self, cx: &mut Cx<Self>, i: usize) {
        let place = self.here();
        let (b, p) = &*place;
        let (Some(item), Some(cell)) = (self.items.get(i), p.apps.get(i)) else { return };
        // The focused window first: the window rows act on it.
        let mut windows = item.windows.clone();
        if let Some(k) = windows.iter().position(|w| self.windows.iter().any(|s| s.id == *w && s.focused)) {
            windows.swap(0, k);
        }
        let fullscreen = windows.first().is_some_and(|w| self.windows.iter().any(|s| s.id == *w && s.fullscreen));
        let scale = self.id.and_then(|id| cx.win(id)).map_or(1.0, |d| d.ui.scale());
        let icon = item.app.and_then(|a| self.apps[a].icon_at((48.0 * scale).round() as u32));
        let menu = AppMenu { name: self.name_of(item), app: item.app, pinnable: item.app.is_some(), pinned: item.pinned, windows, fullscreen, icon };
        let cell = (b.0 + cell.0, b.1, cell.2, b.3);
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

    /// Opens the menu `of` over `r`, a part of the strip on the dock's surface.
    fn open_menu_at(&mut self, cx: &mut Cx<Self>, r: R, of: MenuOf) {
        let Some(g) = self.geom else { return };
        // The dock is centred on the bottom edge: the button on the screen.
        let (sx, sy, _, _) = self.screen_rect(g.w, g.h);
        let anchor = (sx + r.0, sy + r.1, r.2, r.3);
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
        // In the tone of the app it is about: the window in use has told its own.
        let of_app = match &of {
            MenuOf::App(m) => m.windows.first().and_then(|w| self.windows.iter().find(|s| s.id == *w)).filter(|w| !w.focused),
            MenuOf::Ai => None,
        };
        let asked = match of_app {
            Some(w) => tone::ask(&w.app_id, bus::DOCK).then(|| w.app_id.clone()),
            None => {
                if !matches!(&of, MenuOf::App(m) if m.windows.is_empty()) {
                    cx.set_tint(id, self.tone.tint());
                }
                None
            }
        };
        self.menu = Some(MenuSurface { id, menu: None, anchor, of, asked, shot: None });
    }

    fn close_menu(&mut self, cx: &mut Cx<Self>) {
        if let Some(m) = self.menu.take() {
            cx.destroy(m.id);
            self.menu_gone(cx);
        }
    }

    /// A menu closed: the dock may hide again after the usual delay.
    fn menu_gone(&mut self, cx: &mut Cx<Self>) {
        if self.pointer.is_none() {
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
                    cx.mark_area(id, geom::union(before, after));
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

    /// Has the picture of the menu's window taken.
    fn take_shot(&mut self, cx: &mut Cx<Self>) {
        let Some(ms) = self.menu.as_mut() else { return };
        let (MenuOf::App(m), Some(size)) = (&ms.of, ms.menu.as_ref().and_then(ContextMenu::picture_size)) else { return };
        let Some(w) = m.windows.first().and_then(|w| self.windows.iter().find(|s| s.id == *w)).filter(|w| !w.handle.is_empty()) else { return };
        let s = cx.win(ms.id).map_or(1.0, |d| d.ui.scale());
        let want = shot::Want {
            name: w.handle.clone(),
            frame: shot::frame_of(w),
            size: ((size.0 * s).round() as u32, (size.1 * s).round() as u32),
            radius: ContextMenu::picture_radius() * s,
        };
        ms.shot = Some(shot::take(want, || {
            bus::send(bus::DOCK, "shot");
        }));
    }

    // ---------- painting ----------

    /// The strip itself and its shadow; `only`: under the field alone.
    fn lay_ground(&mut self, cv: &mut Canvas, body: R, skin: &Skin, only: bool) {
        // Painted for every frame while it changes on every frame.
        let whole = self.pointer.is_some();
        if self.moving || !(only || whole) {
            return self.paint_ground(cv, body, skin);
        }
        let key = (body, *skin, theme::generation(), (cv.width(), cv.height()), cv.scale());
        if self.under.lay(cv, &key) {
            return;
        }
        let s = cv.scale();
        let (at, size) = if whole {
            ((0, 0), ((cv.width() as f32 * s).ceil() as u32, (cv.height() as f32 * s).ceil() as u32))
        } else {
            let (x, y) = cv.origin();
            ((x as u32, y as u32), (cv.raw_width(), cv.raw_height()))
        };
        self.under = Backdrop::default();
        if let Some(mut pm) = Pixmap::new(size.0, size.1) {
            self.paint_ground(&mut Canvas::scaled(pm.as_mut(), at.0, at.1, key.3 .0, key.3 .1, s), body, skin);
            self.under = Backdrop { key: Some(key), at, px: Some(pm) };
        }
        if !self.under.lay(cv, &key) {
            self.paint_ground(cv, body, skin);
        }
    }

    fn paint_ground(&self, cv: &mut Canvas, body: R, skin: &Skin) {
        let t = theme::current();
        let radius = t.num("dock.radius") * self.strip.k;
        let (x, y, w, h) = body;
        if t.flag("style.shadows") {
            let (far, down, dark) = if tint::grey() { PLAIN_SHADOW } else { SHADOW };
            let dark = (dark * t.num("style.shadow_strength")).min(1.0);
            soft_shadow(cv, (x, y, w, h, radius), far, down, lite_ui::rgba(0, 0, 0, dark));
        }
        if skin.edge.alpha() > 0.0 {
            // A ring, not a filled shape under the strip: glass shows what is under it.
            fill_ring(cv, (x - 1.0, y - 1.0, w + 2.0, h + 2.0, radius + 1.0), (x, y, w, h, radius), skin.edge);
        }
        lite_ui::glass::fill(cv, lite_ui::glass::Kind::Dock, body, radius, skin.ground);
    }

    /// App `i` in its cell `r`.
    fn paint_app(&mut self, cv: &mut Canvas, i: usize, r: R, skin: &Skin) {
        let k = self.strip.k;
        let open = &self.names[i].open;
        let (e, opening) = (open.value().clamp(0.0, 1.0), open.running());
        let hover = self.fx.get(Hit::App(i));
        let clear = CALM + (1.0 - CALM) * hover.max(e);
        let ink = mix_ok(skin.text, skin.accent, e);
        let s = strip::ICON * k;
        let cx = r.0 + self.strip.pad + s / 2.0;
        let cy = r.1 + r.3 / 2.0 - n("dock.lift") * k * hover;
        self.paint_icon(cv, i, (cx, cy), s, hover, fade(ink, clear));
        let item = &self.items[i];
        if !item.windows.is_empty() && e < 1.0 {
            fill_circle(cv, cx, r.1 + r.3 - 11.0 * k, 2.0 * k, fade(skin.dot, clear * (1.0 - e)));
        }
        if e > 0.0 {
            let name = self.name_of(item);
            let x = r.0 + self.strip.pad + s + strip::NAME_GAP * k * e;
            let (y, max) = (baseline(r.1, r.3, NAME * k), strip::NAME_MAX * k);
            let text = &mut self.text;
            if opening {
                let part = (x, r.1, max * e, r.3);
                lite_ui::canvas::clipped(cv, part, |cv| {
                    text.draw(cv, &name, x, y, NAME * k, Weight::Bold, fade(ink, e));
                });
            } else {
                text.draw_fit(cv, &name, x, y, NAME * k, Weight::Bold, ink, max + 0.5);
            }
        }
    }

    /// The icon of app `i` in the middle of `at`, `s` large and larger under the pointer.
    fn paint_icon(&mut self, cv: &mut Canvas, i: usize, at: (f32, f32), s: f32, hover: f32, ink: Color) {
        let app = self.items[i].app.map(|a| &self.apps[a]);
        let glyph = app.and_then(|a| a.lite_icon.as_deref()).filter(|n| icon::exists(n));
        let big = (s * GROWN).round();
        // At rest and grown it is drawn at its size; in between the grown one, smaller.
        let still = if hover < 0.01 { Some(s) } else if hover > 0.99 { Some(big) } else { None };
        if let (Some(name), Some(s)) = (glyph, still) {
            if icon::draw(cv, name, at.0, at.1, s, ink) {
                return;
            }
        }
        let size = s + (big - s) * hover;
        let (x, y) = (at.0 - size / 2.0, at.1 - size / 2.0);
        let px = (still.unwrap_or(big) * cv.scale()).round() as u32;
        let solid = Color::from_rgba(ink.red(), ink.green(), ink.blue(), 1.0).unwrap_or(ink);
        let pm = match glyph {
            Some(name) => icon::pixmap(name, px, solid),
            None => app.and_then(|a| a.icon_at(px)),
        };
        match (&pm, still) {
            (Some(pm), None) => {
                if cv.visible(x, y, size, size) {
                    blend_scaled(cv, (**pm).as_ref(), (x, y, size, size), ink.alpha());
                }
            }
            _ => {
                let name = self.name_of(&self.items[i]);
                widgets::icon_tile(cv, &mut self.text, pm.as_deref(), &name, x, y, size, ink.alpha());
            }
        }
    }

    /// The name over the strip of the app in cell `r`, `t` of the way in.
    fn paint_label(&mut self, cv: &mut Canvas, name: &str, r: R, skin: &Skin, t: f32) {
        let b = self.label_rect(name, r, cv.width() as f32);
        let y = b.1 + 4.0 * (1.0 - t);
        if !cv.visible(b.0, y, b.2, b.3) {
            return;
        }
        let (s, theme) = (cv.scale(), theme::generation());
        let of = |l: &Label| l.name == name && l.skin == *skin && l.theme == theme && l.scale == s;
        let i = match self.labels.iter().position(of) {
            Some(i) => i,
            None => {
                let Some(mut picture) = Pixmap::new((b.2 * s).ceil() as u32, (b.3 * s).ceil() as u32) else { return };
                let mut own = Canvas::scaled(picture.as_mut(), 0, 0, b.2 as u32, b.3 as u32, s);
                fill_rrect(&mut own, 0.0, 0.0, b.2, b.3, b.3 / 2.0, skin.label);
                self.text.draw(&mut own, name, 13.0, baseline(0.0, b.3, LABEL), LABEL, Weight::Regular, skin.text);
                self.labels.push(Label { name: name.to_string(), skin: *skin, theme, scale: s, picture });
                self.labels.len() - 1
            }
        };
        let pm = &self.labels[i].picture;
        if t > 0.996 {
            cv.draw_device_pixmap(b.0, b.1, pm.as_ref(), &PixmapPaint::default());
        } else {
            blend_faded(cv, pm.as_ref(), b.0, y, t);
        }
    }

    fn label_rect(&self, name: &str, r: R, wide: f32) -> R {
        let w = self.text.width(name, LABEL, Weight::Regular).ceil() + 26.0;
        let x = (r.0 + r.2 / 2.0 - w / 2.0).min(wide - w).max(0.0);
        (x.round(), r.1 - 6.0 - 28.0, w, 28.0)
    }

    /// Where the icon of the app in `cell` is, at any size, and the dot under it: what
    /// changes when the pointer comes or goes.
    fn icon_rect(&self, cell: R) -> R {
        let k = self.strip.k;
        let (s, lift) = (strip::ICON * k, n("dock.lift") * k);
        let big = (s * GROWN).round();
        let (cx, cy) = (cell.0 + self.strip.pad + s / 2.0, cell.1 + cell.3 / 2.0);
        let top = cy - big / 2.0 - lift.max(0.0);
        let end = cell.1 + cell.3 - 9.0 * k;
        geom::inflate((cx - big / 2.0, top, big, end - top), 1.5)
    }

    /// What plays: the title, and the cover melting in from the right with the button on it.
    fn paint_now(&mut self, cv: &mut Canvas, body: R, p: &Places, skin: &Skin) {
        if !cv.visible(body.0 + p.now.0, body.1, p.now.2, body.3) {
            return;
        }
        let Some(t) = self.now.track() else { return };
        let k = self.strip.k;
        if let Some(pm) = self.now.cover().filter(|_| self.strip.cover) {
            let (right, top) = if tint::grey() { strip::PLAIN_COVER_AT } else { (0.0, 0.0) };
            let x = body.0 + body.2 - right * k - pm.width() as f32 / cv.scale();
            cv.draw_device_pixmap(x, body.1 + top * k, pm.as_ref(), &PixmapPaint::default());
        }
        let b = p.button;
        let button = IconButton::draw(if t.playing { pause_solid } else { play_solid }).size(14.0 * k);
        let button = if self.strip.cover { button.over_picture() } else { button.color(skin.text).fill(fade(skin.text, 0.14)) };
        button.paint(cv, (body.0 + b.0, body.1 + b.1, b.2, b.3), self.fx.get(Hit::Pause));
        if self.strip.title > 0.0 {
            let x = body.0 + p.title;
            let (one, two) = (TITLE * k * 1.25, ARTIST_LINE * k * 1.25);
            let top = body.1 + (body.3 - one - two) / 2.0;
            let max = self.strip.title + 1.0;
            let artist = !t.artist.is_empty();
            let y = if artist { baseline(top, one, TITLE * k) } else { baseline(body.1, body.3, TITLE * k) };
            self.text.draw_fit(cv, &t.title, x, y, TITLE * k, Weight::Bold, skin.text, max);
            if artist {
                self.text.draw_fit(cv, &t.artist, x, baseline(top + one, two, ARTIST_LINE * k), ARTIST * k, Weight::Regular, skin.muted, max);
            }
        }
    }
}

impl App for Dock {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        // Menus are full-screen surfaces; the dock sits centered at the bottom,
        // lowered by its slide.
        let origin = match self.geom {
            Some(g) if self.menu.as_ref().is_none_or(|m| m.id != id) => {
                let s = self.screen_rect(g.w, g.h);
                (s.0, s.1 + (g.h as f32 * self.slide.value()).round())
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
        if !self.shown() {
            return; // hidden: a transparent strip that reveals the dock on hover
        }
        let skin = self.skin();
        let (body, p) = self.body(cv.width() as f32, cv.scale(), false);
        let field = self.field_rect(body);
        let only = self.ai.is_some() && geom::contains(geom::inflate(field, 1.5), cv.clip());
        self.lay_ground(cv, body, &skin, only);
        if let Some(ai) = &self.ai {
            let radius = theme::current().num("dock.radius") * self.strip.k;
            ai.face.paint(cv, (body.0, body.1, self.strip.assistant, body.3), radius, ai.face.ink(skin.accent));
        }
        if only {
            return;
        }
        let cell = |i: usize| p.apps.get(i).map(|r| (body.0 + r.0, body.1, r.2, body.3));
        let held = self.drag.as_ref().filter(|d| d.moving).and_then(|d| Some((self.items.iter().position(|it| it.app_id == d.app_id)?, d.x)));
        for i in 0..self.items.len() {
            if let Some(r) = cell(i).filter(|r| held.is_none_or(|h| h.0 != i) && cv.visible(r.0 - 4.0, r.1, r.2 + 8.0, r.3)) {
                self.paint_app(cv, i, r, &skin);
            }
        }
        self.paint_now(cv, body, &p, &skin);
        if let Some((i, x)) = held {
            if let Some(r) = cell(i) {
                self.paint_app(cv, i, (x - r.2 / 2.0, r.1, r.2, r.3), &skin);
            }
            return;
        }
        for i in 0..self.items.len() {
            let t = self.fx.get(Hit::App(i));
            if let Some(r) = cell(i).filter(|_| t > 0.004 && !self.items[i].focused) {
                let name = self.name_of(&self.items[i]);
                self.paint_label(cv, &name, r, &skin, t);
            }
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if self.menu.as_ref().is_some_and(|m| m.id == id) {
            return self.menu_pointer(cx, ev);
        }
        match ev {
            Pointer::Enter { x, y } => {
                self.pointer = Some((x, y));
                self.hide_at = None;
                self.update(cx);
                let h = self.hit(x, y);
                self.hover(h);
            }
            Pointer::Motion { x, y } => {
                self.pointer = Some((x, y));
                self.drag_to(cx, x);
                let h = self.hit(x, y).filter(|_| self.drag.as_ref().is_none_or(|d| !d.moving));
                self.hover(h);
            }
            Pointer::Leave => {
                self.pointer = None;
                self.drag = None;
                self.under = Backdrop::default(); // the whole ground is only for the pointer
                self.labels.clear();
                self.hover(None);
                self.hide_at = Some(Instant::now() + Duration::from_secs_f32(n("dock.hide_delay")));
            }
            Pointer::Press { button, x, y } => self.press(cx, button, x, y),
            Pointer::Release { button: BTN_LEFT, .. } => {
                self.drop_app(cx);
                let now = now_ms();
                if let Some(ai) = self.ai.as_mut() {
                    if let Some(g) = ai.face.gestures.release(now) {
                        ai.gesture(g, now);
                    }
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
        let Some(entries) = entries else { return };
        let bounds = (w as f32, h as f32);
        // Over the middle of its button, a little above the strip.
        let (x, y, bw, bh) = ms.anchor;
        let wide = ContextMenu::open(&self.text, entries.clone(), ms.anchor, bounds).rect.2;
        let over = ((x + (bw - wide) / 2.0).round(), y - 12.0, wide, bh + strip::BOTTOM + 12.0);
        ms.menu = Some(ContextMenu::open(&self.text, entries, over, bounds));
        self.take_shot(cx);
        cx.mark(id);
    }

    /// The dock's output went away: sized and placed again on the one it got.
    fn reopened(&mut self, cx: &mut Cx<Self>, id: Id) {
        if self.id == Some(id) {
            self.geom = None;
            self.region = None;
            self.pointer = None;
            self.drag = None;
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
            ai.face.sync_theme();
        }
        let skin = Skin::of(self.tone.tint());
        self.skins = (skin, skin);
        self.region = None; // the corners may have changed
        self.update(cx);
        cx.mark_all();
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if let Some(rest) = msg.strip_prefix("ai ") {
            // Its look shows with the field's next step.
            if self.ai.as_mut().is_some_and(|ai| ai.message(rest, now_ms()) == ai::Change::Room) {
                self.update(cx);
                if let Some(id) = self.id {
                    cx.mark(id);
                }
            }
        } else if let Some(json) = msg.strip_prefix("player ") {
            if self.now.player(json) {
                self.played(cx);
            } else {
                self.update(cx);
            }
        } else if let Some((app, tint)) = tone::parse(msg) {
            if let Some(m) = self.menu.as_ref().filter(|m| m.asked.as_deref() == Some(app)) {
                cx.set_tint(m.id, tint);
            }
            if self.tone.message(msg) {
                self.retone();
            }
        } else {
            match msg {
                "media" => {
                    if self.now.refresh() {
                        self.played(cx);
                    }
                }
                "cover" => {
                    if self.now.take() {
                        self.played(cx);
                    }
                }
                "shot" => {
                    let Some(ms) = self.menu.as_mut() else { return };
                    if let (Some(pm), Some(m)) = (ms.shot.as_ref().and_then(|s| s.try_recv().ok()), ms.menu.as_mut()) {
                        if let Some(r) = m.set_picture(Rc::new(pm)) {
                            cx.mark_area(ms.id, r);
                        }
                    }
                }
                "reload" => {
                    self.settings = Settings::load();
                    self.apps = apps::load(i18n::language());
                    // lite-chat installed or removed since.
                    if ai::chat_installed() != self.ai.is_some() {
                        self.ai = ai::chat_installed().then(ai::Ai::new);
                        self.synced = false;
                    }
                    self.geom = None; // the size may have changed
                    self.rebuild(cx);
                    if let Some(id) = self.id {
                        cx.mark(id);
                    }
                }
                _ => {}
            }
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if self.hide_at.is_some_and(|t| Instant::now() >= t) {
            self.hide_at = None;
            self.update(cx);
        }
        self.step_movements(cx);
        self.slide_to_place(cx);
        if !self.synced {
            // A dock (re)started next to a window, a running chat and player: what do they do?
            self.synced = true;
            self.tone.again();
            if self.ai.is_some() {
                bus::send(bus::CHAT, "ai sync");
            }
            self.now.start();
        }
        let now = now_ms();
        if let Some(ai) = self.ai.as_mut() {
            if let Some(g) = ai.face.gestures.poll(now) {
                ai.gesture(g, now);
            }
        }
        self.step_field(cx, now);
    }

    fn animating(&self, id: Id) -> bool {
        self.id == Some(id) && self.shown() && (self.fx_running || self.slide.running())
    }

    fn wake_in(&self) -> Option<Duration> {
        let hide = self.hide_at.map(|t| t.saturating_duration_since(Instant::now()) + Duration::from_millis(5));
        let now = now_ms();
        let field = self.ai.as_ref().and_then(|a| {
            // Unseen, the dots wait: only the gestures and the end of an error count.
            let at = if self.field_on() && !self.field_waits { a.face.deadline() } else { a.face.hidden_deadline() };
            at.map(|t| Duration::from_micros(((t - now).max(0.0) * 1000.0) as u64 + 500))
        });
        let step = self.next.map(|t| t.saturating_duration_since(Instant::now()) + Duration::from_micros(500));
        [hide, field, step].into_iter().flatten().min()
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
            let skin = Skin::of(None);
            let mut dock = Dock {
                text: Text::new(),
                settings: Settings::load(),
                apps: apps::load(i18n::language()),
                ipc: sway::Ipc::connect(),
                windows: Vec::new(),
                output: (1024, 600),
                items: Vec::new(),
                names: Vec::new(),
                fx: Fades::default(),
                fx_running: false,
                moving: false,
                id: None,
                geom: None,
                strip: Strip::fit(&Content::default(), 1.0, 1024.0, false),
                region: None,
                pointer: None,
                hide_at: None,
                slide: Anim::new(0.0),
                up: true,
                over: false,
                margin: 0,
                tone: tone::Follower::new(bus::DOCK),
                skins: (skin, skin),
                turn: Anim::new(1.0),
                ai: ai::chat_installed().then(ai::Ai::new),
                now: now::Now::default(),
                drag: None,
                menu: None,
                synced: false,
                field_waits: false,
                under: Backdrop::default(),
                place: RefCell::default(),
                step: None,
                stepped: Vec::new(),
                next: None,
                labels: Vec::new(),
            };
            (dock.fx.fade_in, dock.fx.fade_out) = (HOVER_TIME, HOVER_TIME);
            dock.refresh_windows(cx);
            dock
        });
    }
}

/// The pause sign, filled as [`play_solid`] is: seen on any cover.
fn pause_solid(cv: &mut Canvas, cx: f32, cy: f32, px: f32, color: Color) {
    let k = px / 24.0;
    for x in [-7.5, 2.0] {
        fill_rrect(cv, cx + x * k, cy - 8.5 * k, 5.5 * k, 17.0 * k, 1.5 * k, color);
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

    /// A part of the kept ground is what is painted there, and only of the same strip.
    #[test]
    fn the_ground_is_copied_in_place() {
        theme::register(theme::BASE);
        let skin = Skin { ground: Color::WHITE, label: Color::WHITE, edge: Color::WHITE, text: Color::WHITE, muted: Color::WHITE, accent: Color::WHITE, dot: Color::WHITE };
        let key: GroundKey = ((36.0, 40.0, 100.0, 62.0), skin, 1, (20, 10), 1.0);
        let mut px = Pixmap::new(12, 8).unwrap();
        for (i, p) in px.data_mut().chunks_exact_mut(4).enumerate() {
            p.fill(i as u8);
        }
        let kept = Backdrop { key: Some(key), at: (4, 1), px: Some(px) };
        let lay = |x: u32, y: u32, w: u32, h: u32, key: &GroundKey| {
            let mut to = Pixmap::new(w, h).unwrap();
            let done = kept.lay(&mut Canvas::new(to.as_mut(), x, y, 20, 10), key);
            done.then(|| to.data().chunks_exact(4).map(|p| p[0]).collect::<Vec<_>>())
        };
        assert_eq!(lay(6, 2, 2, 2, &key), Some(vec![14, 15, 26, 27]));
        assert_eq!(lay(4, 1, 12, 8, &key).map(|v| v.len()), Some(96));
        // Outside of it, or of another strip: not here.
        assert_eq!(lay(3, 2, 2, 2, &key), None);
        assert_eq!(lay(15, 2, 2, 2, &key), None);
        assert_eq!(lay(6, 2, 2, 2, &((36.0, 40.0, 120.0, 62.0), skin, 1, (20, 10), 1.0)), None);
    }

    #[test]
    fn app_menu_rows_follow_the_windows() {
        let mut m = AppMenu { name: "Notes".into(), app: Some(0), pinnable: true, pinned: true, ..AppMenu::default() };
        assert!(matches!(&m.entries()[0], Entry::Heading(n) if n == "Notes"));
        assert_eq!(ids(&m), [app_id::OPEN, app_id::PIN]);
        m.windows = vec![7];
        // An open one is headed by a picture of its window, with a button to close it.
        assert!(matches!(&m.entries()[0], Entry::Picture(p) if p.title == "Notes" && p.close.as_ref().is_some_and(|c| c.id == app_id::CLOSE)));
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

    #[test]
    fn the_strip_takes_the_tone_of_the_window() {
        lite_core::theme::init();
        let near = |a: Color, b: Color| [a.red() - b.red(), a.green() - b.green(), a.blue() - b.blue(), a.alpha() - b.alpha()].iter().all(|d| d.abs() < 0.005);
        let none = Skin::of(None);
        assert!(near(none.ground, fade(theme::current().color("palette.tone"), 0.9)));
        let warm = Skin::of(Some(Tint::new(25.0, 0.05)));
        assert!(warm.ground != none.ground && warm.accent != none.accent);
        // Half way is neither, and the text is ahead of the ground.
        let half = Skin::mix(&none, &warm, 0.5);
        assert!(half.ground != none.ground && half.ground != warm.ground);
        assert!(near(Skin::mix(&none, &warm, 0.8).text, warm.text));
        assert_eq!(Skin::mix(&none, &warm, 1.0), warm);
        assert!(near(Skin::mix(&none, &warm, 0.0).ground, none.ground));
    }
}
