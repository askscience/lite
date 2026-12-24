//! One screen of the overview: its workspaces, the windows on them, where each is at
//! this moment and how it is painted.
//!
//! Every window is a [`Tile`] with a place of its own in the layout of its workspace;
//! the workspaces stand side by side and a camera ([`Screen::slide`]) looks at one.
//! What is seen is worked out from the clock alone ([`Screen::at`]), so every motion
//! can be cut short by the next one, from wherever things are.
//!
//! There are two ways to the screen. With a GPU in the compositor each picture is a
//! sprite ([`lite_ui::sprites`]) and a frame moves them ([`Screen::compose`]); without
//! one everything is painted on the surface itself, at rest, and nothing flies.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use lite_core::apps::{self, App as DesktopApp};
use lite_core::sway::{Desk, Win};
use lite_core::theme::{accent, app_icon, c};
use lite_ui::access::{self, Info, Role};
use lite_ui::anim::{Anim, Ease, Fades, FAST, NORMAL, SLOW};
use lite_ui::app::{window_frame, Id};
use lite_ui::button::IconButton;
use lite_ui::canvas::{fill_ring, fill_rrect, rrect_path, round_corners, soft_shadow};
use lite_ui::color::{fade, mix};
use lite_ui::field::{self, TextField};
use lite_ui::geom::inflate;
use lite_ui::i18n::{self, t};
use lite_ui::sprites::{Picture, Sprite, Stage};
use lite_ui::tiny_skia::{Color, FillRule, FilterQuality, GradientStop, LinearGradient, Paint, Pixmap, PixmapPaint, Point, SpreadMode, Transform};
use lite_ui::{icon, inside, rgba, Canvas, Text, Weight, R};

use crate::ground::{self, Ground};
use crate::plan;

/// The corners of a window's picture, logical pixels.
const RADIUS: f32 = 12.0;
/// The shadow under a window: how far it reaches and how much it drops.
const SHADOW: f32 = 30.0;
const DROP: f32 = 10.0;
/// A sprite's shadow is painted this much smaller than the screen's pixels, and
/// begins this far inside the window, so its soft start never shows at the edge.
const SHADOW_SHRINK: f32 = 4.0;
const SHADOW_IN: f32 = 4.0;
/// How much a window grows under the pointer.
const LIFT: f32 = 0.02;
/// Air between two workspaces while they slide by.
const BETWEEN: f32 = 60.0;
/// The miniatures follow their windows this often.
const THUMBS: Duration = Duration::from_millis(1000);
/// The side of the cross that closes a window.
const CROSS: f32 = 28.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Search,
    Clear,
    /// A window, by its sway id.
    Tile(i64),
    Close(i64),
    /// A workspace, by its place in [`Screen::desks`].
    Desk(usize),
    Plus,
}

/// Where a dragged window can be let go.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    Desk(usize),
    /// A new workspace before this one.
    Before(usize),
    Plus,
}

pub struct Drag {
    pub id: i64,
    pub from: (f32, f32),
    pub at: (f32, f32),
    pub moving: bool,
    /// Where in the window the pointer holds it, 0 to 1 each way.
    grip: (f32, f32),
    /// 0: as large as it was; 1: small, on its way.
    small: Anim,
    /// 1: over a workspace, as large as it will stand there.
    over: Anim,
}

/// The apps, found once for all windows.
#[derive(Default)]
pub struct Apps(HashMap<String, Option<Rc<DesktopApp>>>);

impl Apps {
    fn get(&mut self, app_id: &str) -> Option<Rc<DesktopApp>> {
        self.0.entry(app_id.to_string()).or_insert_with(|| apps::find(app_id, i18n::language()).map(Rc::new)).clone()
    }

    /// Reads them again at the next opening.
    pub fn forget(&mut self) {
        self.0.clear();
    }
}

/// The three sprites of a window.
struct Flying {
    shadow: Sprite,
    picture: Sprite,
    label: Sprite,
    shown: bool,
}

pub struct Tile {
    pub win: Win,
    /// The app's name.
    pub name: String,
    app: Option<Rc<DesktopApp>>,
    pub desk: usize,
    /// Its place in its workspace's layout: from where, to where, how far.
    from: R,
    to: R,
    moved: Anim,
    /// Whether the search lets it show.
    shows: Anim,
    lift: Anim,
    /// Its place on the real desktop, while the overview opens or closes.
    home: Option<R>,
    /// Let go on another workspace: it goes into that miniature.
    dive: Option<(R, R, Anim)>,
    pic: Option<Picture>,
    /// `pic` is the window itself, not a card that stands for it.
    real: bool,
    /// `pic` is not on its sprite yet.
    fresh: bool,
    thumb: Option<Pixmap>,
    pub thumb_at: Option<Instant>,
    shadow: Option<(Picture, (u32, u32))>,
    label: Option<(Picture, (u32, String, bool))>,
    fly: Option<Flying>,
}

impl Tile {
    /// The window's own picture, to keep.
    pub fn picture(&self) -> Option<Pixmap> {
        self.pic.as_ref().filter(|_| self.real).and_then(Picture::pixmap).map(|p| p.to_owned())
    }
}

pub struct Screen {
    pub root: Id,
    pub name: String,
    /// The output on the layout, logical pixels.
    pub out: (i32, i32, i32, i32),
    /// How much of its top the bar keeps.
    pub top: i32,
    pub size: (f32, f32),
    pub scale: f32,
    pub stage: Stage,
    /// Everything is painted on the surface, nothing flies.
    pub plain: bool,
    pub desks: Vec<Desk>,
    pub current: usize,
    pub tiles: Vec<Tile>,
    pub plan: plan::Stage,
    slide: Anim,
    /// 0: the desktop as it is; 1: the overview.
    pub open: f32,
    /// This screen has the keyboard and the search.
    pub main: bool,
    pub query: TextField,
    pub chosen: Option<i64>,
    /// The keyboard chose it: the pointer leaving does not take it back.
    pub by_key: bool,
    ring_on: Anim,
    pub fx: Fades<Hit>,
    pub drag: Option<Drag>,
    /// A number is free for one more workspace.
    pub more: bool,
    /// What stands in for the background until it is made, under it.
    base: Option<(Sprite, Picture)>,
    ground: Option<Sprite>,
    ground_pic: Option<Picture>,
    ground_map: Option<Pixmap>,
    ground_in: Anim,
    small: Option<Pixmap>,
    small_fit: Option<Pixmap>,
    /// The same, for the place of a new workspace.
    plus_fit: Option<Pixmap>,
    minis: Vec<Option<Pixmap>>,
    ring: Option<Sprite>,
    ring_pic: Option<(Picture, (u32, u32))>,
    cross: Option<Sprite>,
    cross_pic: Option<(Picture, bool)>,
    /// The sprites were made or their windows changed order.
    unsorted: bool,
}

/// What a new screen is made of.
pub struct Setup {
    pub root: Id,
    pub name: String,
    pub out: (i32, i32, i32, i32),
    pub top: i32,
    pub scale: f32,
    pub stage: Stage,
    pub plain: bool,
    pub main: bool,
}

/// Whether window `w` has a margin with its shadow inside its geometry.
fn margin(w: &Win) -> f32 {
    if w.floating && !w.fullscreen && w.app_id.starts_with("lite-") {
        window_frame() as f32
    } else {
        0.0
    }
}

/// The part of the window that is not its shadow, on the layout.
pub fn body(w: &Win) -> (i32, i32, i32, i32) {
    let m = margin(w) as i32;
    (w.rect.0 + m, w.rect.1 + m, (w.rect.2 - 2 * m).max(1), (w.rect.3 - 2 * m).max(1))
}

/// The same as parts of its size, for a capture that takes all of it.
pub fn crop(w: &Win) -> (f32, f32) {
    let m = margin(w);
    (m / w.rect.2.max(1) as f32, m / w.rect.3.max(1) as f32)
}

/// Goes there from here at once, or only `to` when nothing should move.
fn restart(a: &mut Anim, dur: Duration, still: bool) {
    a.set(if still { 1.0 } else { 0.0 });
    a.to(1.0, dur, Ease::OutCubic);
}

fn near(a: R, b: R) -> bool {
    (a.0 - b.0).abs() < 0.6 && (a.1 - b.1).abs() < 0.6 && (a.2 - b.2).abs() < 0.6 && (a.3 - b.3).abs() < 0.6
}

impl Screen {
    pub fn new(s: Setup) -> Screen {
        let size = (s.out.2 as f32, (s.out.3 - s.top) as f32);
        Screen {
            root: s.root,
            name: s.name,
            out: s.out,
            top: s.top,
            size,
            scale: s.scale,
            stage: s.stage,
            plain: s.plain,
            desks: Vec::new(),
            current: 0,
            tiles: Vec::new(),
            plan: plan::Stage::default(),
            slide: Anim::new(0.0),
            open: 0.0,
            main: s.main,
            query: TextField::new(""),
            chosen: None,
            by_key: false,
            ring_on: Anim::new(0.0),
            fx: Fades::default(),
            drag: None,
            more: true,
            base: None,
            ground: None,
            ground_pic: None,
            ground_map: None,
            ground_in: Anim::new(0.0),
            small: None,
            small_fit: None,
            plus_fit: None,
            minis: Vec::new(),
            ring: None,
            ring_pic: None,
            cross: None,
            cross_pic: None,
            unsorted: true,
        }
    }

    // ---------- what there is ----------

    /// Takes the workspaces as sway tells them (all of them: it picks its own).
    pub fn set(&mut self, all: &[Desk], apps: &mut Apps) {
        let was = self.all_laid();
        let desks: Vec<Desk> = all.iter().filter(|d| d.output == self.name).cloned().collect();
        let current = desks.iter().position(|d| d.visible).unwrap_or(0);
        // The camera stays on the workspace it looks at, whatever number it has now.
        let shift = match self.desks.get(self.current) {
            Some(old) => match desks.iter().position(|d| d.name == old.name) {
                Some(j) => j as f32 - self.current as f32,
                None if current >= self.current => -1.0,
                None => 0.0,
            },
            None => current as f32,
        };
        let first = self.desks.is_empty();
        let camera = self.slide.value() + shift;
        let mut old: Vec<Tile> = std::mem::take(&mut self.tiles);
        let order: Vec<i64> = old.iter().map(|t| t.win.id).collect();
        for (d, desk) in desks.iter().enumerate() {
            for win in &desk.windows {
                match old.iter().position(|t| t.win.id == win.id) {
                    Some(i) => {
                        let mut t = old.swap_remove(i);
                        (t.win, t.desk) = (win.clone(), d);
                        self.tiles.push(t);
                    }
                    None => {
                        let app = apps.get(&win.app_id);
                        self.tiles.push(Tile {
                            name: app.as_ref().map_or_else(|| win.app_id.clone(), |a| a.name.clone()),
                            app,
                            win: win.clone(),
                            desk: d,
                            from: R::default(),
                            to: R::default(),
                            moved: Anim::new(1.0),
                            shows: Anim::new(1.0),
                            lift: Anim::new(0.0),
                            home: None,
                            dive: None,
                            pic: None,
                            real: false,
                            fresh: false,
                            thumb: None,
                            thumb_at: None,
                            shadow: None,
                            label: None,
                            fly: None,
                        });
                    }
                }
            }
        }
        self.unsorted |= !self.tiles.iter().map(|t| t.win.id).eq(order);
        let look = |d: &[Desk]| d.iter().map(|d| (d.name.clone(), d.windows.iter().map(|w| (w.id, w.rect)).collect::<Vec<_>>())).collect::<Vec<_>>();
        if look(&desks) != look(&self.desks) {
            self.minis = vec![None; desks.len()];
        }
        self.desks = desks;
        self.current = current;
        if first || self.plain {
            self.slide.set(current as f32);
        } else if shift != 0.0 || self.slide.target() != current as f32 {
            self.slide.set(camera);
            self.slide.to(current as f32, SLOW, Ease::OutCubic);
        }
        if self.chosen.is_some_and(|id| !self.tiles.iter().any(|t| t.win.id == id)) {
            self.chosen = None;
        }
        if self.drag.as_ref().is_some_and(|d| !self.tiles.iter().any(|t| t.win.id == d.id)) {
            self.drag = None;
        }
        self.lay(&was);
    }

    /// Works out every place again; the windows go there from where they are seen
    /// (`was`: their places before the change).
    fn lay(&mut self, was: &[(i64, R)]) {
        let q = plan::snap_of(self.scale);
        let aspect = self.out.2 as f32 / self.out.3.max(1) as f32;
        self.plan = plan::stage(self.size.0, self.size.1, self.desks.len(), self.more, aspect, q);
        if !self.main {
            // No search here: the windows take its room.
            let a = &mut self.plan.area;
            let up = a.1 - self.plan.search.1;
            (a.1, a.3) = (a.1 - up, a.3 + up);
        }
        let screen_h = self.out.3 as f32;
        let place = |tiles: &[&Tile]| {
            let real: Vec<R> = tiles.iter().map(|t| self.real(&t.win)).collect();
            plan::arrange(&real, self.plan.area, screen_h, self.plan.label(), q)
        };
        let searching = self.searching();
        let mut to: Vec<(i64, R)> = Vec::new();
        for d in 0..self.desks.len() {
            let on: Vec<&Tile> = self.tiles.iter().filter(|t| t.desk == d).collect();
            to.extend(on.iter().map(|t| t.win.id).zip(place(&on)));
        }
        if searching {
            let found: Vec<&Tile> = self.tiles.iter().filter(|t| self.fits(t)).collect();
            to.extend(found.iter().map(|t| t.win.id).zip(place(&found)));
        }
        for i in 0..self.tiles.len() {
            let id = self.tiles[i].win.id;
            let Some(new) = to.iter().rev().find(|x| x.0 == id).map(|x| x.1) else { continue };
            let shown = !searching || self.fits(&self.tiles[i]);
            let seen = was.iter().find(|x| x.0 == id).map(|x| x.1);
            let off = self.offset(i);
            let plain = self.plain;
            let t = &mut self.tiles[i];
            t.shows.to(shown as u8 as f32, if plain { Duration::ZERO } else { NORMAL }, Ease::OutCubic);
            // A window that is still under way there goes on as it was.
            let same = near(t.to, new);
            t.to = new;
            let from = match seen {
                Some(r) => (r.0 - off, r.1, r.2, r.3),
                None => new,
            };
            if plain || near(from, new) {
                t.from = new;
                t.moved.set(1.0);
            } else if !same || !t.moved.running() || !near(plan::lerp(t.from, t.to, t.moved.value()), from) {
                t.from = from;
                restart(&mut t.moved, SLOW, false);
            }
        }
    }

    /// The surface got its size, or the scale changed.
    pub fn resized(&mut self, size: (f32, f32), scale: f32) {
        if size == self.size && scale == self.scale {
            return;
        }
        (self.size, self.scale) = (size, scale);
        (self.small_fit, self.plus_fit) = (None, None);
        self.minis.fill(None);
        self.lay(&[]);
    }

    pub fn searching(&self) -> bool {
        !self.query.text().trim().is_empty()
    }

    /// Whether `t` is what is searched for.
    pub fn fits(&self, t: &Tile) -> bool {
        let q = self.query.text().trim().to_lowercase();
        let (title, name) = (t.win.title.to_lowercase(), t.name.to_lowercase());
        q.split_whitespace().all(|p| title.contains(p) || name.contains(p))
    }

    /// The search changed: only what fits stays, from every workspace.
    pub fn searched(&mut self) {
        let was = self.all_laid();
        self.lay(&was);
        let first = self.searching().then(|| self.listed().first().map(|&i| self.tiles[i].win.id)).flatten();
        self.choose(first, true);
    }

    /// The windows shown now, by their place in `tiles`.
    pub fn listed(&self) -> Vec<usize> {
        let searching = self.searching();
        (0..self.tiles.len()).filter(|&i| if searching { self.fits(&self.tiles[i]) } else { self.tiles[i].desk == self.current }).collect()
    }

    pub fn index(&self, id: i64) -> Option<usize> {
        self.tiles.iter().position(|t| t.win.id == id)
    }

    pub fn choose(&mut self, id: Option<i64>, by_key: bool) {
        self.by_key = by_key && id.is_some();
        if id == self.chosen && (id.is_none() || self.ring_on.target() > 0.0) {
            return;
        }
        if id.is_some() {
            if id != self.chosen {
                self.ring_on.set(if self.plain { 1.0 } else { 0.0 });
            }
            self.chosen = id;
            self.ring_on.to(1.0, FAST, Ease::OutCubic);
        } else {
            if self.plain {
                self.chosen = None;
            }
            self.ring_on.to(0.0, FAST, Ease::OutCubic);
        }
    }

    // ---------- where things are ----------

    /// Where a window is on the real desktop, in the surface's coordinates.
    fn real(&self, w: &Win) -> R {
        let b = body(w);
        ((b.0 - self.out.0) as f32, (b.1 - self.out.1 - self.top) as f32, b.2 as f32, b.3 as f32)
    }

    /// How far to the side the layout of tile `i` is seen.
    fn offset(&self, i: usize) -> f32 {
        let t = &self.tiles[i];
        if self.searching() && self.fits(t) {
            return 0.0;
        }
        (t.desk as f32 - self.slide.value()) * (self.size.0 + BETWEEN)
    }

    /// Where the layout has tile `i` now, neither lifted nor held.
    fn laid(&self, i: usize) -> R {
        let t = &self.tiles[i];
        let r = plan::lerp(t.from, t.to, t.moved.value());
        (r.0 + self.offset(i), r.1, r.2, r.3)
    }

    fn all_laid(&self) -> Vec<(i64, R)> {
        (0..self.tiles.len()).map(|i| (self.tiles[i].win.id, self.laid(i))).collect()
    }

    /// Where tile `i` is seen now, before the flight of an opening or a closing.
    pub fn at(&self, i: usize) -> R {
        let t = &self.tiles[i];
        if let Some((from, to, a)) = &t.dive {
            return plan::lerp(*from, *to, a.value());
        }
        let r = self.laid(i);
        if let Some(d) = self.drag.as_ref().filter(|d| d.moving && d.id == t.win.id) {
            // Small enough to see where it goes.
            let small = (self.size.0 * 0.16).min(r.2);
            let there = self.plan.minis.first().map_or(small, |m| self.in_mini(&t.win, *m).2.min(small));
            let k = (r.2 + (small + (there - small) * d.over.value() - r.2) * d.small.value()) / r.2;
            let (w, h) = (r.2 * k, r.3 * k);
            return (d.at.0 - d.grip.0 * w, d.at.1 - d.grip.1 * h, w, h);
        }
        plan::grown(r, 1.0 + LIFT * t.lift.value())
    }

    /// Where tile `i` is on the screen this moment, and how much of it shows.
    fn seen(&self, i: usize) -> (R, f32) {
        let t = &self.tiles[i];
        let r = self.at(i);
        let mut a = t.shows.value();
        if let Some((_, _, d)) = &t.dive {
            a *= 1.0 - d.value().powi(3);
        }
        if self.open >= 1.0 {
            return (r, a);
        }
        match t.home {
            // At the very start and end the real window shows through: the change
            // from one to the other is not seen.
            Some(h) => (plan::lerp(h, r, self.open), a * (self.open * 8.0).min(1.0)),
            None => (r, a * self.veil()),
        }
    }

    /// How much of the background and of the controls shows.
    pub fn veil(&self) -> f32 {
        (self.open * 3.0).min(1.0)
    }

    /// The opening begins: the windows on the desktop start from their places.
    pub fn take_off(&mut self) {
        for i in 0..self.tiles.len() {
            let home = (self.tiles[i].desk == self.current).then(|| self.real(&self.tiles[i].win));
            self.tiles[i].home = home;
        }
    }

    /// The closing begins, with the desktop as it will be: what is seen flies home,
    /// and the windows of a workspace chosen in the row come out of its miniature.
    pub fn land(&mut self, all: &[Desk], apps: &mut Apps) {
        self.drag = None;
        let was: Vec<(i64, R)> = (0..self.tiles.len()).map(|i| (self.tiles[i].win.id, self.at(i))).collect();
        let minis: Vec<(String, R)> = self.desks.iter().map(|d| d.name.clone()).zip(self.plan.minis.iter().copied()).collect();
        let (query, desk) = (std::mem::replace(&mut self.query, TextField::new("")), self.desks.get(self.current).map(|d| d.name.clone()));
        let found: Vec<i64> = if query.text().trim().is_empty() { Vec::new() } else { self.tiles.iter().filter(|t| t.shows.target() > 0.0).map(|t| t.win.id).collect() };
        self.set(all, apps);
        self.slide.set(self.current as f32);
        let on = (0.0, 0.0, self.size.0, self.size.1);
        for i in 0..self.tiles.len() {
            let id = self.tiles[i].win.id;
            let old = was.iter().find(|x| x.0 == id).map(|x| x.1);
            let here = self.tiles[i].desk == self.current;
            let visible = old.is_some_and(|r| lite_ui::overlaps(r, on)) && (found.is_empty() || found.contains(&id));
            let start = match old.filter(|_| visible) {
                Some(r) => Some(r),
                None if here && desk.as_deref() != self.desks.get(self.current).map(|d| d.name.as_str()) => minis.iter().find(|m| Some(&m.0) == self.desks.get(self.current).map(|d| &d.name)).map(|m| self.in_mini(&self.tiles[i].win, m.1)),
                None => None,
            };
            let home = here.then(|| self.real(&self.tiles[i].win));
            let off = self.offset(i);
            let t = &mut self.tiles[i];
            t.dive = None;
            t.home = home;
            t.lift.set(0.0);
            match start {
                Some(r) => {
                    t.from = (r.0 - off, r.1, r.2, r.3);
                    t.to = t.from;
                    t.moved.set(1.0);
                    t.shows.set(1.0);
                }
                // Neither here nor there: it just goes.
                None => t.shows.set(0.0),
            }
        }
    }

    /// The rectangle of window `w` in the miniature `m` of its workspace.
    fn in_mini(&self, w: &Win, m: R) -> R {
        let k = m.2 / self.out.2.max(1) as f32;
        let b = body(w);
        (m.0 + (b.0 - self.out.0) as f32 * k, m.1 + (b.1 - self.out.1) as f32 * k, b.2 as f32 * k, b.3 as f32 * k)
    }

    pub fn close_rect(r: R) -> R {
        (r.0 + r.2 - CROSS - 7.0, r.1 + 7.0, CROSS, CROSS)
    }

    pub fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if self.main && inside(self.plan.search, x, y) {
            let clear = field::search_parts(self.plan.search, !self.query.is_empty()).clear;
            return Some(if clear.is_some_and(|r| inside(r, x, y)) { Hit::Clear } else { Hit::Search });
        }
        if self.plan.plus.is_some_and(|r| inside(mini_touch(r), x, y)) {
            return Some(Hit::Plus);
        }
        if let Some(i) = self.plan.minis.iter().position(|r| inside(mini_touch(*r), x, y)) {
            return Some(Hit::Desk(i));
        }
        for i in self.listed().into_iter().rev() {
            let (r, id) = (self.at(i), self.tiles[i].win.id);
            // The cross is there once the window is chosen, never under a first touch.
            if self.chosen == Some(id) && inside(Self::close_rect(r), x, y) {
                return Some(Hit::Close(id));
            }
            let foot = (r.0 + r.2 / 2.0 - self.plan.icon / 2.0, r.1 + r.3, self.plan.icon, self.plan.label());
            if inside(r, x, y) || inside(foot, x, y) {
                return Some(Hit::Tile(id));
            }
        }
        None
    }

    /// What is painted anew on the surface when `h` changes its look.
    pub fn rect_of(&self, h: Hit) -> R {
        match h {
            Hit::Search | Hit::Clear => self.plan.search,
            Hit::Tile(id) | Hit::Close(id) => self.index(id).map(|i| self.tile_area(i)).unwrap_or_default(),
            Hit::Desk(i) => self.plan.minis.get(i).map(|r| inflate(mini_touch(*r), 6.0)).unwrap_or_default(),
            Hit::Plus => self.plan.plus.map(|r| inflate(mini_touch(r), 6.0)).unwrap_or_default(),
        }
    }

    /// Everything of tile `i`, with its shadow, ring and title.
    pub fn tile_area(&self, i: usize) -> R {
        let r = self.at(i);
        let side = SHADOW.max((150.0 - r.2) / 2.0);
        (r.0 - side, r.1 - SHADOW, r.2 + 2.0 * side, r.3 + SHADOW + (SHADOW + DROP).max(self.plan.label() + 6.0))
    }

    /// Where a window let go at (`x`, `y`) goes; `None` where it already is.
    pub fn drop_at(&self, x: f32, y: f32) -> Option<Target> {
        let d = self.drag.as_ref()?;
        let reach = |r: R| inflate(mini_touch(r), 6.0);
        if self.more && self.plan.plus.is_some_and(|r| inside(reach(r), x, y)) {
            return Some(Target::Plus);
        }
        if let Some(i) = plan::between(&self.plan.minis, x, y).filter(|_| self.more) {
            return Some(Target::Before(i));
        }
        let i = self.plan.minis.iter().position(|r| inside(reach(*r), x, y))?;
        (self.index(d.id).map(|t| self.tiles[t].desk) != Some(i)).then_some(Target::Desk(i))
    }

    pub fn press(&mut self, id: i64, x: f32, y: f32) {
        let Some(i) = self.index(id) else { return };
        let r = self.at(i);
        let grip = (((x - r.0) / r.2).clamp(0.0, 1.0), ((y - r.1) / r.3).clamp(0.0, 1.0));
        self.drag = Some(Drag { id, from: (x, y), at: (x, y), moving: false, grip, small: Anim::new(0.0), over: Anim::new(0.0) });
    }

    /// The pointer goes on with a window held; true once it is under way.
    pub fn pull(&mut self, x: f32, y: f32, slop: f32) -> bool {
        let plain = self.plain;
        let Some(d) = self.drag.as_mut() else { return false };
        d.at = (x, y);
        if !d.moving && (x - d.from.0).hypot(y - d.from.1) >= slop {
            d.moving = true;
            d.small.to(1.0, if plain { Duration::ZERO } else { NORMAL }, Ease::OutCubic);
            self.unsorted = true;
        }
        let moving = d.moving;
        let over = f32::from(u8::from(moving && self.drop_at(x, y).is_some()));
        if let Some(d) = self.drag.as_mut().filter(|d| d.over.target() != over) {
            d.over.to(over, if plain { Duration::ZERO } else { FAST }, Ease::OutCubic);
        }
        moving
    }

    /// Lets the window go: back to its place, or into the miniature at `to`.
    pub fn release(&mut self, to: Option<Target>) {
        let Some(i) = self.drag.as_ref().and_then(|d| self.index(d.id)) else { return self.drag = None };
        let was = self.at(i);
        self.drag = None;
        self.unsorted = true;
        if self.plain {
            return;
        }
        let into = match to {
            Some(Target::Desk(d)) => self.plan.minis.get(d).copied(),
            Some(Target::Plus) => self.plan.plus,
            _ => None,
        };
        if let Some(m) = into {
            let mut a = Anim::new(0.0);
            a.to(1.0, NORMAL, Ease::OutCubic);
            self.tiles[i].dive = Some((was, self.in_mini(&self.tiles[i].win, m), a));
        } else {
            let off = self.offset(i);
            let t = &mut self.tiles[i];
            t.from = (was.0 - off, was.1, was.2, was.3);
            restart(&mut t.moved, NORMAL, false);
        }
    }

    // ---------- pictures ----------

    /// The pictures wanted now: window, its name for captures, width in device
    /// pixels, the part to cut off, and whether to go on taking it. With `rest`
    /// (nothing moves) the workspaces beside this one get theirs at full size too.
    pub fn wants(&self, rest: bool) -> Vec<(i64, &str, u32, (f32, f32), bool)> {
        let listed = self.listed();
        let mini = self.plan.minis.first().map_or(0.1, |m| m.2 / self.out.2.max(1) as f32);
        (0..self.tiles.len())
            .map(|i| {
                let t = &self.tiles[i];
                let here = listed.contains(&i);
                let beside = rest && t.desk.abs_diff(self.current) == 1;
                let w = if here || beside { t.to.2 } else { (body(&t.win).2 as f32 * mini * 1.5).max(48.0) };
                (t.win.id, t.win.handle.as_str(), (w * self.scale).round().max(1.0) as u32, crop(&t.win), here && !self.plain)
            })
            .collect()
    }

    /// Whether window `id` shows itself, not a card.
    pub fn has(&self, id: i64) -> bool {
        self.index(id).is_some_and(|i| self.tiles[i].real)
    }

    /// How many windows show themselves.
    pub fn pictured(&self) -> usize {
        self.tiles.iter().filter(|t| t.real).count()
    }

    /// The size of tile `i`'s picture in device pixels.
    pub fn picture_size(&self, i: usize) -> (u32, u32) {
        let t = self.tiles[i].to;
        ((t.2 * self.scale).round().max(1.0) as u32, (t.3 * self.scale).round().max(1.0) as u32)
    }

    /// A new picture of window `id`; gives back the one it takes the place of.
    pub fn put(&mut self, id: i64, mut p: Picture) -> Option<Picture> {
        let i = self.index(id)?;
        let t = &mut self.tiles[i];
        // The corners are round at the size of the layout, whatever the picture's.
        p.round(RADIUS * p.size().0 as f32 / t.to.2.max(1.0));
        let old = t.pic.replace(p).filter(|_| t.real);
        (t.real, t.fresh) = (true, true);
        if t.thumb_at.is_none_or(|at| at.elapsed() >= THUMBS) {
            t.thumb = None;
            t.thumb_at = Some(Instant::now());
            let d = t.desk;
            if let Some(m) = self.minis.get_mut(d) {
                *m = None;
            }
        }
        old
    }

    /// A tinted card with the app's icon for a window that has no picture.
    fn card(&mut self, i: usize, text: &mut Text) {
        let (w, h) = self.picture_size(i);
        // A card needs no more pixels than show its icon sharp.
        let Some(mut p) = self.stage.picture(w, h) else { return };
        let scale = self.scale;
        let t = &mut self.tiles[i];
        let (lw, lh) = (t.to.2, t.to.3);
        let tint = t.app.as_ref().and_then(|a| a.icon_at(32)).and_then(|p| tint_of(&p)).unwrap_or_else(accent);
        p.paint((lw.ceil() as u32, lh.ceil() as u32), scale, |cv| card(cv, text, t.app.as_deref(), &t.name, (0.0, 0.0, lw, lh), tint, 1.0));
        p.round(RADIUS * scale);
        (t.pic, t.real, t.fresh) = (Some(p), false, true);
    }

    pub fn ground(&mut self, g: Ground) {
        self.small = Some(g.small);
        (self.small_fit, self.plus_fit) = (None, None);
        self.minis.fill(None);
        if self.plain {
            self.ground_map = Some(g.large);
            return;
        }
        if let Some(mut p) = self.stage.picture(g.large.width(), g.large.height()) {
            p.copy(&g.large);
            let new = self.ground.is_none();
            if new {
                self.ground = self.stage.sprite();
            }
            if let Some(s) = &mut self.ground {
                if new {
                    s.below_parent(&self.stage);
                }
                s.show(&p);
            }
            self.ground_pic = Some(p);
            self.ground_in.to(1.0, if self.base.is_some() { SLOW } else { FAST }, Ease::Linear);
            self.unsorted = true;
        }
    }

    /// A plain dark ground, for an opening that cannot wait for the background.
    pub fn stand_in(&mut self) {
        if self.plain || self.grounded() {
            return;
        }
        let Some((mut s, mut p)) = self.stage.sprite().zip(self.stage.picture(4, 4)) else { return };
        p.paint((4, 4), 1.0, |cv| cv.fill(dark()));
        s.show(&p);
        s.below_parent(&self.stage);
        self.base = Some((s, p));
        self.unsorted = true;
    }

    pub fn grounded(&self) -> bool {
        self.small.is_some()
    }

    // ---------- motion ----------

    /// Whether anything of this screen moves by itself (the opening apart).
    pub fn moving(&self) -> bool {
        self.slide.running()
            || self.ring_on.running()
            || (self.ground.is_some() && self.ground_in.running())
            || self.drag.as_ref().is_some_and(|d| d.small.running() || d.over.running())
            || self.fx.moving()
            || self.tiles.iter().any(|t| t.moved.running() || t.shows.running() || t.lift.running() || t.dive.is_some())
    }

    /// Ends what has arrived.
    pub fn settle(&mut self) {
        for t in &mut self.tiles {
            if t.dive.as_ref().is_some_and(|d| !d.2.running()) {
                t.dive = None;
                t.from = t.to;
                t.moved.set(1.0);
            }
        }
        let hovered = self.chosen.filter(|_| !self.by_key || self.fx.current() == self.chosen.map(Hit::Tile));
        let lifted = hovered.filter(|_| self.ring_on.target() > 0.0 && !self.plain && self.drag.is_none());
        for t in &mut self.tiles {
            t.lift.to((lifted == Some(t.win.id)) as u8 as f32, NORMAL, Ease::OutCubic);
        }
        if self.ring_on.target() == 0.0 && !self.ring_on.running() {
            self.chosen = None;
        }
    }

    /// Brings the sprites where the clock says. Returns whether the surface must be
    /// committed for it.
    pub fn compose(&mut self, text: &mut Text) -> bool {
        if self.plain {
            return false;
        }
        let whole = (0.0, 0.0, self.size.0, self.size.1);
        let veil = self.veil();
        let mut changed = false;
        if let Some((b, _)) = &mut self.base {
            b.place(whole);
            b.fade(veil);
            changed |= b.commit();
        }
        if let Some(g) = &mut self.ground {
            g.place(whole);
            g.fade(veil * self.ground_in.value());
            changed |= g.commit();
        }
        let labels = ((self.open - 0.55) / 0.45).clamp(0.0, 1.0);
        let held = self.drag.as_ref().filter(|d| d.moving).map(|d| d.id);
        for i in 0..self.tiles.len() {
            let (r, a) = self.seen(i);
            if a <= 0.002 || !lite_ui::overlaps(inflate(r, SHADOW + DROP), whole) {
                if let Some(f) = self.tiles[i].fly.as_mut().filter(|f| f.shown) {
                    for s in [&mut f.shadow, &mut f.picture, &mut f.label] {
                        s.hide();
                        changed |= s.commit();
                    }
                    f.shown = false;
                }
                continue;
            }
            self.dress(i, text);
            let icon = self.plan.icon;
            let t = &mut self.tiles[i];
            let (Some(f), Some(pic), Some((shadow, _)), Some((label, _))) = (&mut t.fly, &t.pic, &t.shadow, &t.label) else { continue };
            if !f.shown {
                f.shadow.show(shadow);
                f.label.show(label);
            }
            if !f.shown || t.fresh {
                f.picture.show(pic);
                t.fresh = false;
            }
            f.shown = true;
            f.picture.place(r);
            f.picture.fade(a);
            // The shadow is the layout's, stretched with the window.
            let (kx, ky) = (r.2 / t.to.2.max(1.0), r.3 / t.to.3.max(1.0));
            f.shadow.place((r.0 - SHADOW * kx, r.1 - SHADOW * ky, r.2 + 2.0 * SHADOW * kx, r.3 + (2.0 * SHADOW + DROP) * ky));
            f.shadow.fade(a * veil);
            let (lw, lh) = label_size(t.to.2, icon);
            f.label.place((r.0 + (r.2 - lw) / 2.0, r.1 + r.3 - icon / 2.0 - LABEL_TOP, lw, lh));
            f.label.fade(if held == Some(t.win.id) { 0.0 } else { a * labels });
            for s in [&mut f.shadow, &mut f.picture, &mut f.label] {
                changed |= s.commit();
            }
        }
        changed |= self.crown(labels, held.is_some());
        if std::mem::take(&mut self.unsorted) {
            self.sort();
            changed = true;
        }
        changed
    }

    /// Makes what tile `i` still needs to be shown.
    fn dress(&mut self, i: usize, text: &mut Text) {
        if self.tiles[i].pic.is_none() {
            self.card(i, text);
        }
        if self.tiles[i].fly.is_none() {
            if let (Some(shadow), Some(picture), Some(label)) = (self.stage.sprite(), self.stage.sprite(), self.stage.sprite()) {
                self.tiles[i].fly = Some(Flying { shadow, picture, label, shown: false });
                self.unsorted = true;
            }
        }
        let (stage, scale, icon) = (&self.stage, self.scale, self.plan.icon);
        let t = &mut self.tiles[i];
        let size = (t.to.2 as u32, t.to.3 as u32);
        if t.shadow.as_ref().is_none_or(|s| s.1 != size) {
            let k = (scale / SHADOW_SHRINK).max(0.25);
            let (w, h) = (t.to.2 + 2.0 * SHADOW, t.to.3 + 2.0 * SHADOW + DROP);
            if let Some(mut p) = stage.picture((w * k).ceil() as u32, (h * k).ceil() as u32) {
                p.paint((w.ceil() as u32, h.ceil() as u32), k, |cv| {
                    let b = (SHADOW + SHADOW_IN, SHADOW + SHADOW_IN, t.to.2 - 2.0 * SHADOW_IN, t.to.3 - 2.0 * SHADOW_IN, RADIUS);
                    soft_shadow(cv, b, SHADOW + SHADOW_IN - 2.0, DROP, shadow_color());
                });
                if let Some(f) = t.fly.as_mut().filter(|f| f.shown) {
                    f.shadow.show(&p);
                }
                t.shadow = Some((p, size));
            }
        }
        let title = if t.win.title.is_empty() { t.name.clone() } else { t.win.title.clone() };
        if t.label.as_ref().is_none_or(|l| l.1 .0 != size.0 || l.1 .1 != title || l.1 .2 != t.real) {
            let (lw, lh) = label_size(t.to.2, icon);
            if let Some(mut p) = stage.picture((lw * scale).round() as u32, (lh * scale).round() as u32) {
                p.paint((lw as u32, lh as u32), scale, |cv| label(cv, text, t.app.as_deref(), &t.name, &title, (0.0, 0.0, lw, lh), icon, t.real));
                if let Some(f) = t.fly.as_mut().filter(|f| f.shown) {
                    f.label.show(&p);
                }
                t.label = Some((p, (size.0, title, t.real)));
            }
        }
    }

    /// The ring around the chosen window and its cross.
    fn crown(&mut self, labels: f32, held: bool) -> bool {
        let mut changed = false;
        let on = self.chosen.and_then(|id| self.index(id)).filter(|&i| !held && self.seen(i).1 > 0.5);
        let strength = self.ring_on.value() * labels;
        let Some(i) = on.filter(|_| strength > 0.0) else {
            for s in [&mut self.ring, &mut self.cross].into_iter().flatten() {
                s.hide();
                changed |= s.commit();
            }
            return changed;
        };
        let (r, _) = self.seen(i);
        let to = self.tiles[i].to;
        if self.ring.is_none() || self.cross.is_none() {
            (self.ring, self.cross) = (self.stage.sprite(), self.stage.sprite());
            self.unsorted = true;
        }
        let (w, h) = (to.2 + 2.0 * RING, to.3 + 2.0 * RING);
        let px = |v: f32| (v * self.scale).round() as u32;
        let size = (px(w), px(h));
        let hot = self.fx.current() == Some(Hit::Close(self.tiles[i].win.id));
        if let Some(s) = &mut self.ring {
            if self.ring_pic.as_ref().is_none_or(|p| p.1 != size) {
                if let Some(mut p) = self.stage.picture(size.0, size.1) {
                    p.paint((w as u32, h as u32), self.scale, |cv| ring(cv, (RING, RING, to.2, to.3)));
                    s.show(&p);
                    self.ring_pic = Some((p, size));
                }
            } else if let Some((p, _)) = self.ring_pic.as_ref().filter(|_| !s.shown()) {
                s.show(p);
            }
            s.place(inflate(r, RING * r.2 / to.2.max(1.0)));
            s.fade(strength);
            changed |= s.commit();
        }
        if let Some(s) = &mut self.cross {
            if self.cross_pic.as_ref().is_none_or(|p| p.1 != hot) {
                if let Some(mut p) = self.stage.picture(px(CROSS), px(CROSS)) {
                    p.paint((CROSS as u32, CROSS as u32), self.scale, |cv| IconButton::new("ui/close").over_picture().paint(cv, (0.0, 0.0, CROSS, CROSS), hot as u8 as f32));
                    s.show(&p);
                    self.cross_pic = Some((p, hot));
                }
            } else if let Some((p, _)) = self.cross_pic.as_ref().filter(|_| !s.shown()) {
                s.show(p);
            }
            s.place(Self::close_rect(r));
            s.fade(strength);
            changed |= s.commit();
        }
        changed
    }

    /// Puts the sprites over each other as the windows are: shadows behind the
    /// surface, then the pictures, the ring, icons and titles, the cross; the window
    /// held over all.
    fn sort(&mut self) {
        let held = self.drag.as_ref().filter(|d| d.moving).map(|d| d.id);
        let mut order: Vec<usize> = (0..self.tiles.len()).filter(|&i| self.tiles[i].fly.is_some()).collect();
        order.sort_by_key(|&i| Some(self.tiles[i].win.id) == held);
        // Right under the surface each: the background, sent there last, would hide
        // them, so it goes first.
        for g in self.base.as_mut().map(|b| &mut b.0).into_iter().chain(&mut self.ground) {
            g.below_parent(&self.stage);
        }
        for &i in &order {
            if let Some(f) = &mut self.tiles[i].fly {
                f.shadow.below_parent(&self.stage);
            }
        }
        let mut flies: Vec<&mut Flying> = Vec::with_capacity(order.len());
        for t in self.tiles.iter_mut() {
            flies.extend(t.fly.as_mut());
        }
        let ids: Vec<usize> = {
            let mut sorted: Vec<usize> = order.clone();
            sorted.sort_unstable();
            order.iter().filter_map(|i| sorted.iter().position(|s| s == i)).collect()
        };
        for k in 1..ids.len() {
            let [a, b] = pair(&mut flies, ids[k - 1], ids[k]);
            b.picture.above(&a.picture);
        }
        let (Some(&first), Some(&top)) = (ids.first(), ids.last()) else { return };
        if let Some(r) = &mut self.ring {
            r.above(&flies[top].picture);
        }
        // Each right over the ring (or the topmost picture): the first ends up topmost.
        for &k in &ids {
            match &self.ring {
                Some(r) => flies[k].label.above(r),
                None if k == top => {
                    let f = &mut *flies[k];
                    f.label.above(&f.picture);
                }
                None => {
                    let [t, f] = pair(&mut flies, top, k);
                    f.label.above(&t.picture);
                }
            }
        }
        if let Some(c) = &mut self.cross {
            c.above(&flies[first].label);
        }
        // The order goes with the parent's commit, but a sprite's own commit is what
        // tells that there is one.
        for f in flies {
            for s in [&mut f.shadow, &mut f.picture, &mut f.label] {
                s.commit();
            }
        }
        for s in [&mut self.ground, &mut self.ring, &mut self.cross].into_iter().flatten().chain(self.base.as_mut().map(|b| &mut b.0)) {
            s.commit();
        }
    }

    // ---------- painting ----------

    /// Everything on the surface itself.
    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text) {
        let whole = (0.0, 0.0, self.size.0, self.size.1);
        if self.plain {
            match &self.ground_map {
                Some(g) if (g.width(), g.height()) == ((self.size.0 * self.scale).round() as u32, (self.size.1 * self.scale).round() as u32) => cv.draw_device_pixmap(0.0, 0.0, g.as_ref(), &PixmapPaint::default()),
                Some(g) => {
                    let (kx, ky) = (self.size.0 / g.width() as f32, self.size.1 / g.height() as f32);
                    let how = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
                    cv.draw_pixmap(0, 0, g.as_ref(), &how, Transform::from_scale(kx, ky), None);
                }
                None => {
                    let mut c = c("overview.faded");
                    c.set_alpha(1.0);
                    cv.fill(c);
                }
            }
        }
        if self.main {
            self.query.focused = true;
            let (sh, ch) = (self.fx.get(Hit::Search), self.fx.get(Hit::Clear));
            // The field's ground is see-through: a panel under it, or dark words on the veil.
            let r = self.plan.search;
            fill_rrect(cv, r.0, r.1, r.2, r.3, field::radius(r.3), c("palette.panel"));
            field::search_bar(cv, text, self.plan.search, &self.query, t("lite.overview.search"), sh, ch);
        }
        let listed = self.listed();
        if listed.is_empty() {
            let a = self.plan.area;
            let (glyph, words) = if self.searching() { ("ui/search", t("lite.overview.nothing")) } else { ("ui/window", t("lite.overview.empty")) };
            let (x, y) = (a.0 + a.2 / 2.0, a.1 + a.3 / 2.0);
            icon::draw(cv, glyph, x, y - 24.0, 52.0, fade(ink(), 0.5));
            let words = text.fit(words, 16.0, Weight::Medium, a.2 - 32.0);
            text.draw_center(cv, &words, x, (y + 32.0).round(), 16.0, Weight::Medium, ink());
        }
        let target = self.drag.as_ref().filter(|d| d.moving).and_then(|d| self.drop_at(d.at.0, d.at.1));
        for i in 0..self.desks.len() {
            self.mini(cv, text, i, target);
        }
        self.plus(cv, target);
        if self.plain {
            let held = self.drag.as_ref().filter(|d| d.moving).map(|d| d.id);
            for &i in &listed {
                if held != Some(self.tiles[i].win.id) {
                    self.tile(cv, text, i, false);
                }
            }
            if let Some(i) = held.and_then(|id| self.index(id)) {
                self.tile(cv, text, i, true);
            }
        }
        if cv.asks() && lite_ui::overlaps(cv.clip(), whole) {
            for &i in &listed {
                let t = &self.tiles[i];
                let name = if t.win.title.is_empty() || t.win.title == t.name { t.name.clone() } else { format!("{}, {}", t.win.title, t.name) };
                access::add(cv, self.at(i), || Info::new(Role::Item, &name).on(self.chosen == Some(t.win.id)));
            }
        }
    }

    /// A window painted on the surface (nothing flies).
    fn tile(&mut self, cv: &mut Canvas, text: &mut Text, i: usize, held: bool) {
        let a = self.tile_area(i);
        if !cv.visible(a.0, a.1, a.2, a.3) {
            return;
        }
        if self.tiles[i].pic.is_none() {
            self.card(i, text);
        }
        let r = self.at(i);
        let icon = self.plan.icon;
        let chosen = self.chosen == Some(self.tiles[i].win.id) && !held;
        let hot = self.fx.get(Hit::Close(self.tiles[i].win.id));
        let t = &self.tiles[i];
        soft_shadow(cv, (r.0, r.1, r.2, r.3, RADIUS), SHADOW * 0.7, DROP * 0.6, shadow_color());
        if let Some(p) = t.pic.as_ref().and_then(Picture::pixmap) {
            let s = cv.scale();
            let (kx, ky) = (r.2 * s / p.width() as f32, r.3 * s / p.height() as f32);
            if (kx - 1.0).abs() < 0.01 && (ky - 1.0).abs() < 0.01 {
                cv.draw_device_pixmap(r.0, r.1, p, &PixmapPaint::default());
            } else {
                let how = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
                cv.draw_pixmap(0, 0, p, &how, Transform::from_row(kx / s, 0.0, 0.0, ky / s, r.0, r.1), None);
            }
        }
        if held {
            return;
        }
        if chosen {
            ring(cv, r);
        }
        let (lw, lh) = label_size(t.to.2, icon);
        let title = if t.win.title.is_empty() { &t.name } else { &t.win.title };
        label(cv, text, t.app.as_deref(), &t.name, title, ((r.0 + (r.2 - lw) / 2.0).round(), r.1 + r.3 - icon / 2.0 - LABEL_TOP, lw, lh), icon, t.real);
        if chosen {
            IconButton::new("ui/close").over_picture().paint(cv, Self::close_rect(r), hot);
        }
    }

    /// Workspace `i` in the row: a small desktop with its name.
    fn mini(&mut self, cv: &mut Canvas, text: &mut Text, i: usize, target: Option<Target>) {
        let r = self.plan.minis[i];
        let area = inflate(mini_touch(r), 6.0);
        if !cv.visible(area.0, area.1, area.2, area.3) {
            return;
        }
        let radius = mini_radius(r);
        let hover = self.fx.get(Hit::Desk(i));
        let (on, aimed) = (i == self.current, target == Some(Target::Desk(i)));
        if target == Some(Target::Before(i)) {
            // Between the two: a line where the new one opens.
            let x = (self.plan.minis[i - 1].0 + self.plan.minis[i - 1].2 + r.0) / 2.0;
            fill_rrect(cv, x - 1.5, r.1, 3.0, r.3, 1.5, accent());
        }
        if self.minis[i].is_none() {
            self.minis[i] = self.small_desk(i, text, r);
        }
        soft_shadow(cv, (r.0, r.1, r.2, r.3, radius), 9.0, 3.0, fade(shadow_color(), 0.7));
        if let Some(p) = &self.minis[i] {
            cv.draw_device_pixmap(r.0, r.1, p.as_ref(), &PixmapPaint::default());
        }
        if hover > 0.004 && !on {
            fill_rrect(cv, r.0, r.1, r.2, r.3, radius, fade(rgba(255, 255, 255, 1.0), 0.10 * hover));
        }
        if on || aimed {
            fill_ring(cv, outset(r, 4.0, radius), outset(r, 1.5, radius), accent());
        } else {
            fill_ring(cv, outset(r, 1.0, radius), outset(r, 0.0, radius), fade(ink(), 0.14));
        }
        let name = self.desk_name(i);
        let color = if on { ink() } else { mix(dim(), ink(), hover) };
        let weight = if on { Weight::Medium } else { Weight::Regular };
        let words = text.fit(&name, 12.5, weight, r.2 + 8.0);
        text.draw_center(cv, &words, r.0 + r.2 / 2.0, (r.1 + r.3 + 18.0).round(), 12.5, weight, color);
        access::add(cv, r, || Info::new(Role::Item, &name).on(on));
    }

    pub fn desk_name(&self, i: usize) -> String {
        let d = &self.desks[i];
        if d.num > 0 && d.name == d.num.to_string() {
            i18n::tf("lite.overview.workspace", &[("number", &d.name)])
        } else {
            d.name.clone()
        }
    }

    /// The desktop of workspace `i` as small as `r`, its corners round.
    fn small_desk(&mut self, i: usize, text: &mut Text, r: R) -> Option<Pixmap> {
        let s = self.scale;
        let (w, h) = ((r.2 * s).round().max(1.0) as u32, (r.3 * s).round().max(1.0) as u32);
        if self.small_fit.as_ref().is_none_or(|p| (p.width(), p.height()) != (w, h)) {
            let mut p = Pixmap::new(w, h)?;
            match &self.small {
                Some(big) if big.width() >= w => ground::shrink(big, &mut p),
                Some(big) => {
                    let how = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
                    p.draw_pixmap(0, 0, big.as_ref(), &how, Transform::from_scale(w as f32 / big.width() as f32, h as f32 / big.height() as f32), None);
                }
                None => p.fill(dark()),
            }
            (self.small_fit, self.plus_fit) = (Some(p), None);
        }
        let mut pm = self.small_fit.clone()?;
        // Thumbs first: they borrow the tiles.
        let places: Vec<(usize, R)> = (0..self.tiles.len()).filter(|&k| self.tiles[k].desk == i).map(|k| (k, self.in_mini(&self.tiles[k].win, (0.0, 0.0, r.2, r.3)))).collect();
        for &(k, at) in &places {
            let (tw, th) = ((at.2 * s).round().max(1.0) as u32, (at.3 * s).round().max(1.0) as u32);
            let t = &mut self.tiles[k];
            if t.thumb.as_ref().is_some_and(|p| (p.width(), p.height()) == (tw, th)) || !t.real {
                continue;
            }
            if let Some(p) = &t.pic {
                let (pw, ph) = p.size();
                t.thumb = crate::grab::shrink(p.data(), (pw, ph, pw * 4), false, false, false, (0.0, 0.0, pw as f32, ph as f32), (tw, th));
            }
        }
        {
            let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, r.2.ceil() as u32, r.3.ceil() as u32, s);
            for (k, at) in places {
                let t = &self.tiles[k];
                let radius = (RADIUS * at.2 / t.to.2.max(1.0)).clamp(2.0, 6.0);
                soft_shadow(&mut cv, (at.0, at.1, at.2, at.3, radius), 5.0, 1.5, rgba(0, 0, 0, 0.35));
                match &t.thumb {
                    Some(p) => cv.draw_device_pixmap(at.0, at.1, p.as_ref(), &PixmapPaint::default()),
                    None => {
                        let tint = t.app.as_ref().and_then(|a| a.icon_at(32)).and_then(|p| tint_of(&p)).unwrap_or_else(accent);
                        card(&mut cv, text, t.app.as_deref(), &t.name, at, tint, radius);
                    }
                }
            }
        }
        round_corners(&mut pm, mini_radius(r) * s);
        Some(pm)
    }

    /// The place of a new workspace, at the end of the row.
    fn plus(&mut self, cv: &mut Canvas, target: Option<Target>) {
        let Some(r) = self.plan.plus else { return };
        let area = inflate(mini_touch(r), 6.0);
        if !cv.visible(area.0, area.1, area.2, area.3) {
            return;
        }
        let radius = mini_radius(r);
        let hover = self.fx.get(Hit::Plus);
        // The desktop it will be, not there yet.
        if let Some(p) = &self.small_fit {
            let new = self.plus_fit.get_or_insert_with(|| {
                let mut p = p.clone();
                round_corners(&mut p, radius * self.scale);
                p
            });
            let how = PixmapPaint { opacity: 0.45, ..PixmapPaint::default() };
            cv.draw_device_pixmap(r.0, r.1, new.as_ref(), &how);
        }
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, c("overview.desk"));
        lite_ui::widgets::highlight(cv, r, radius, 0.10, hover);
        if target == Some(Target::Plus) {
            fill_ring(cv, outset(r, 4.0, radius), outset(r, 1.5, radius), accent());
        } else {
            fill_ring(cv, outset(r, 0.0, radius), outset(r, -1.0, radius), fade(ink(), 0.16));
        }
        let side = (r.3 * 0.34).clamp(16.0, 30.0);
        icon::draw(cv, "ui/plus", r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, side, mix(dim(), ink(), hover));
        access::add(cv, r, || Info::new(Role::Button, t("lite.overview.new")));
    }

    /// The miniatures to paint anew.
    pub fn stale(&self) -> Vec<usize> {
        (0..self.minis.len()).filter(|&i| self.minis[i].is_none()).collect()
    }

    /// The look changed: everything painted is painted anew.
    pub fn repaint(&mut self) {
        for t in &mut self.tiles {
            (t.shadow, t.label) = (None, None);
            if !t.real {
                t.pic = None;
            }
        }
        (self.ring_pic, self.cross_pic) = (None, None);
        self.minis.fill(None);
    }

    /// Brings back the layout after a closing was cut short.
    pub fn back(&mut self) {
        let was = self.all_laid();
        self.lay(&was);
    }
}

/// `[&mut v[a], &mut v[b]]`, for two different places.
fn pair<'a, T>(v: &'a mut [T], a: usize, b: usize) -> [&'a mut T; 2] {
    if a < b {
        let (x, y) = v.split_at_mut(b);
        [&mut x[a], &mut y[0]]
    } else {
        let (x, y) = v.split_at_mut(a);
        [&mut y[0], &mut x[b]]
    }
}

/// How far the ring reaches out of a window.
const RING: f32 = 4.0;
/// Air over the icon in a label's picture.
const LABEL_TOP: f32 = 8.0;
/// The icon before a window's title.
const NAME_ICON: f32 = 22.0;

/// A miniature with its name: what the pointer can press.
fn mini_touch(r: R) -> R {
    (r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 4.0 + plan::NAME_H)
}

fn mini_radius(r: R) -> f32 {
    (r.3 * 0.12).clamp(6.0, 14.0)
}

/// `r` grown by `d` on every side, with corners to match, for [`fill_ring`].
fn outset(r: R, d: f32, radius: f32) -> (f32, f32, f32, f32, f32) {
    (r.0 - d, r.1 - d, r.2 + 2.0 * d, r.3 + 2.0 * d, (radius + d).max(0.0))
}

/// Text on the background, which is dark in every theme (as on the lock screen: a
/// light veil over a wallpaper is only a gray one).
fn ink() -> Color {
    c("lock.text")
}

fn dim() -> Color {
    c("lock.dim")
}

/// What stands where the background is not there yet.
fn dark() -> Color {
    let mut c = c("overview.backdrop");
    c.set_alpha(1.0);
    c
}

fn shadow_color() -> Color {
    rgba(0, 0, 0, (0.42 * lite_core::theme::n("style.shadow_strength")).min(0.8))
}

/// The size of the picture with a window's icon and title, `w` wide windows.
fn label_size(w: f32, icon: f32) -> (f32, f32) {
    // Even: centered under the window without falling between two pixels.
    (((w.max(104.0)) / 2.0).ceil() * 2.0, LABEL_TOP + icon + 26.0)
}

fn ring(cv: &mut Canvas, r: R) {
    fill_ring(cv, outset(r, RING, RADIUS), outset(r, RING - 3.0, RADIUS), accent());
}

/// The app's icon and the title; without `badge` (a card shows the icon already) the
/// title alone.
#[allow(clippy::too_many_arguments)]
fn label(cv: &mut Canvas, text: &mut Text, app: Option<&DesktopApp>, name: &str, title: &str, r: R, icon: f32, badge: bool) {
    // The words under the window; the icon stands bare before them.
    let base = (r.1 + LABEL_TOP + icon * 0.75 + 19.0).round();
    let side = if badge { NAME_ICON } else { 0.0 };
    let lead = if badge { side + 8.0 } else { 0.0 };
    let words = text.fit(title, 14.0, Weight::Medium, r.2 - 6.0 - lead);
    let x = (r.0 + (r.2 - lead - text.width(&words, 14.0, Weight::Medium)) / 2.0).round();
    if badge {
        name_icon(cv, text, app, name, x, base - 5.0 - side / 2.0, side);
    }
    text.draw(cv, &words, x + lead, base, 14.0, Weight::Medium, ink());
}

/// An app's icon on the veil, `s` wide: one without a color of its own is in the ink of
/// the words, or a light theme's dark icon would be lost.
fn name_icon(cv: &mut Canvas, text: &mut Text, app: Option<&DesktopApp>, name: &str, x: f32, y: f32, s: f32) {
    let y = y.round();
    let px = (s * cv.scale()).round().max(1.0) as u32;
    let Some(mut pm) = Pixmap::new(px, px) else { return };
    app_icon(&mut Canvas::scaled(pm.as_mut(), 0, 0, s as u32, s as u32, cv.scale()), text, app, name, 0.0, 0.0, s);
    if tint_of(&pm).is_none() {
        let k = ink();
        for p in pm.pixels_mut() {
            let mut c = k;
            c.set_alpha(p.alpha() as f32 / 255.0);
            *p = c.premultiply().to_color_u8();
        }
    }
    cv.draw_device_pixmap(x, y, pm.as_ref(), &PixmapPaint::default());
}

/// A window that has no picture: a card in its app's color with the icon.
fn card(cv: &mut Canvas, text: &mut Text, app: Option<&DesktopApp>, name: &str, r: R, tint: Color, radius: f32) {
    let mut base = c("overview.tile");
    base.set_alpha(1.0);
    // Light from above, as on glass; the plain tone in greys.
    let tint = if lite_ui::tint::grey() { base } else { tint };
    let stops = vec![GradientStop::new(0.0, mix(base, tint, 0.30)), GradientStop::new(1.0, mix(base, tint, 0.12))];
    let light = LinearGradient::new(Point::from_xy(0.0, r.1), Point::from_xy(0.0, r.1 + r.3), stops, SpreadMode::Pad, Transform::identity());
    if let (Some(shader), Some(shape)) = (light, rrect_path(r.0, r.1, r.2, r.3, radius)) {
        let paint = Paint { shader, anti_alias: true, ..Paint::default() };
        cv.fill_path(&shape, &paint, FillRule::Winding, Transform::identity(), None);
    }
    let side = (r.2.min(r.3) * 0.36).clamp(8.0, 112.0).round();
    app_icon(cv, text, app, name, (r.0 + (r.2 - side) / 2.0).round(), (r.1 + (r.3 - side) / 2.0).round(), side);
}

/// The color an icon is of: the mean of its pixels, the vivid ones first. `None` for
/// one without a color of its own.
fn tint_of(p: &Pixmap) -> Option<Color> {
    let mut sum = [0.0f32; 3];
    let mut all = 0.0;
    for q in p.pixels().iter().filter(|q| q.alpha() > 128).map(|q| q.demultiply()) {
        let v = [q.red(), q.green(), q.blue()].map(|v| v as f32 / 255.0);
        let (lo, hi) = (v.iter().copied().fold(1.0, f32::min), v.iter().copied().fold(0.0, f32::max));
        let weight = (hi - lo) * (hi - lo);
        for (s, v) in sum.iter_mut().zip(v) {
            *s += v * weight;
        }
        all += weight;
    }
    (all > 1.0).then(|| Color::from_rgba(sum[0] / all, sum[1] / all, sum[2] / all, 1.0)).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_gives_its_color_and_a_gray_one_none() {
        let mut p = Pixmap::new(16, 16).unwrap();
        p.fill(Color::from_rgba8(200, 200, 200, 255));
        assert!(tint_of(&p).is_none());
        for px in p.data_mut().chunks_exact_mut(4).take(100) {
            px.copy_from_slice(&[20, 60, 220, 255]);
        }
        let c = tint_of(&p).unwrap().to_color_u8();
        assert_eq!((c.red(), c.green(), c.blue()), (20, 60, 220));
    }

    #[test]
    fn two_of_a_list() {
        let mut v = [1, 2, 3];
        let [a, b] = pair(&mut v, 2, 0);
        std::mem::swap(a, b);
        assert_eq!(v, [3, 2, 1]);
        let [a, b] = pair(&mut v, 0, 1);
        std::mem::swap(a, b);
        assert_eq!(v, [2, 3, 1]);
    }

    #[test]
    fn the_shadow_of_a_window_is_no_part_of_it() {
        let w = Win { id: 1, app_id: "firefox".into(), title: String::new(), rect: (10, 20, 300, 200), focused: false, visible: true, fullscreen: false, floating: true, handle: String::new() };
        assert_eq!(body(&w), (10, 20, 300, 200));
        let m = window_frame() as i32;
        let ours = Win { app_id: "lite-files".into(), ..w };
        assert_eq!(body(&ours), (10 + m, 20 + m, 300 - 2 * m, 200 - 2 * m));
        assert_eq!(body(&Win { fullscreen: true, ..ours }), (10, 20, 300, 200));
    }
}
