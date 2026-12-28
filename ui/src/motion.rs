//! Motion that explains where a thing comes from and goes, for every app at once.
//!
//! Apps do nothing for it. While a surface is painted its controls say what they are
//! (a menu's card, a dialog over its veil, the chosen tab), and the surface keeps what
//! they said last time. What is new, gone or changed moves:
//!
//! - **Layers and pages** (menus, popovers, dialogs, sheets, toasts, another page,
//!   another theme): the finished picture is painted once, as without motion, and the
//!   pixels that were on screen before are kept. The frames of the motion blend the
//!   two, the layer moved by whole pixels: no text is painted again, the last frame is
//!   the finished picture itself. The app, the click targets and the access tree are
//!   in their final state from the first frame, so nothing waits for a motion. What is
//!   painted meanwhile shows through, and a motion that is cut short (a menu closed
//!   while it opens) starts the next from the pixels on screen.
//! - **Parts of a control** (a switch's knob, the pill of a tab strip, a progress bar):
//!   the control asks where it is now ([`follow`]) and only its own area is painted
//!   again until it is there.
//!
//! A motion follows what somebody did: things that are on the first picture of a
//! surface, that scroll by or that a program changes on its own are just there.
//! Durations, distance and curve are the theme's (`style.motion_*`),
//! `style.reduced_motion` turns all of it off.
//!
//! How rich it is follows the machine ([`level`]): a compositor on the GPU and spare
//! time bring the slight growth of menus and dialogs, rows that enter one after the
//! other and the shimmer of loading blocks; the netbook class fades and slides. When
//! frames come late, large motions are cut to the layer alone and then dropped, until
//! the machine keeps up again ([`Budget`]).
//!
//! Outside a [`crate::Surface`] (tests, pictures, another toolkit's window) everything
//! here returns the final state.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use crate::anim::{self, Anim, Ease};
use crate::canvas::Canvas;
use crate::geom::{inflate, inside, IRect, R};
use crate::slide::{Fixed, Pane};
use crate::theme;

/// How long after a press or a key what changes is taken for its doing.
const ACT: Duration = Duration::from_millis(500);
/// The same for a part of a control, which may wait for the system's answer.
const ACT_PART: Duration = Duration::from_millis(1500);
/// The most parts of controls remembered for a surface, and pressable spots.
const MAX_PARTS: usize = 96;
const MAX_SPOTS: usize = 24;
/// Room around a layer for its shadow.
const HALO: f32 = 12.0;
/// How small a layer starts on a rich machine.
const GROW: f32 = 0.985;
/// Between one entering row and the next, and the most a row waits.
const STAGGER: Duration = Duration::from_millis(16);
const STAGGER_MOST: Duration = Duration::from_millis(140);

/// Between two steps of the light over loading blocks.
const GLOW: Duration = Duration::from_millis(80);

/// How much motion this machine gets.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    /// Everything is just there.
    Off,
    /// Fades and slides of finished pictures.
    Simple,
    /// Also growth, staggered rows and shimmer.
    Rich,
}

/// The level now: off with reduced motion, rich with a GPU compositor and more than
/// two cores, else simple. `LITE_UI_MOTION=off|simple|rich` overrides the machine.
pub fn level() -> Level {
    static FORCED: std::sync::OnceLock<Option<Level>> = std::sync::OnceLock::new();
    if theme::anim_factor() <= 0.0 {
        return Level::Off;
    }
    let forced = FORCED.get_or_init(|| match std::env::var("LITE_UI_MOTION").as_deref() {
        Ok("off") => Some(Level::Off),
        Ok("simple") => Some(Level::Simple),
        Ok("rich") => Some(Level::Rich),
        _ => None,
    });
    forced.unwrap_or_else(|| if crate::glass::compositor_can_blur() && !crate::machine::is_slow() { Level::Rich } else { Level::Simple })
}

/// What a layer is, which says where it comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// A menu, a calendar, a card over the page: from the side of the press.
    Popover,
    /// Over a veil: rises a little.
    Dialog,
    /// From the bottom edge, all the way.
    Sheet,
    /// A message: from the edge it is near, also with nobody asking.
    Toast,
}

#[derive(Clone, Copy, Debug)]
struct Layer {
    kind: Kind,
    r: R,
    radius: f32,
}

/// A value of a control that moves to where the control says it is.
struct Part {
    key: (i32, i32, u32),
    r: R,
    a: Anim,
    /// What the control was told last.
    told: f32,
    seen: bool,
}

/// What a surface's controls said while it was painted, and what moves on it.
#[derive(Default)]
pub(crate) struct Stage {
    /// When the loading blocks take their next step.
    glow: Option<Instant>,
    /// Something was painted before: only then a thing can be new.
    ready: bool,
    before: Vec<Layer>,
    now: Vec<Layer>,
    /// What the next card painted is.
    next: Option<Kind>,
    chosen_before: Vec<R>,
    chosen: Vec<R>,
    rows_before: usize,
    rows: Vec<R>,
    parts: Vec<Part>,
    /// Buttons lit now, which a press can land on.
    spots: Vec<R>,
    press: Option<(R, Anim)>,
    /// The last press or key, and where it was.
    acted: Option<(Instant, Option<(f32, f32)>)>,
    held: bool,
    /// The chosen part of a strip changed.
    turned: bool,
    /// Something else moves the page already.
    busy: bool,
    theme: bool,
    /// What scrolls, and what lies still over it ([`crate::slide`]).
    panes: Vec<Pane>,
    fixed: Vec<Fixed>,
    /// Those of the paint before.
    kept: Vec<Fixed>,
}

thread_local! {
    static STAGE: RefCell<Stage> = RefCell::new(Stage::default());
    static LIVE: Cell<bool> = const { Cell::new(false) };
}

#[inline]
fn live() -> bool {
    LIVE.with(Cell::get)
}

/// Puts `stage` in place for the controls painted until [`leave`].
pub(crate) fn enter(stage: &mut Stage) {
    STAGE.with(|s| std::mem::swap(&mut *s.borrow_mut(), stage));
    LIVE.with(|l| l.set(true));
}

pub(crate) fn leave(stage: &mut Stage) {
    LIVE.with(|l| l.set(false));
    STAGE.with(|s| std::mem::swap(&mut *s.borrow_mut(), stage));
}

// ---------- what controls say ----------

/// `view` shows its content `offset` scrolled.
pub(crate) fn pane(cv: &Canvas, view: R, offset: f32) {
    if live() {
        let view = cv.on_surface(view).0;
        STAGE.with(|s| {
            let s = &mut *s.borrow_mut();
            if !s.panes.iter().any(|p| near(p.view, view)) {
                s.panes.push(Pane { view, offset });
            }
        });
    }
}

/// Something that lies still over what scrolls.
pub(crate) fn fixed(f: Fixed) {
    if live() {
        STAGE.with(|s| {
            let s = &mut *s.borrow_mut();
            if s.fixed.len() < 64 && !s.fixed.iter().any(|o| near(o.r, f.r)) {
                s.fixed.push(f);
            }
        });
    }
}

/// The next card painted is a `kind`.
#[inline]
pub(crate) fn next(kind: Kind) {
    if live() {
        STAGE.with(|s| s.borrow_mut().next = Some(kind));
    }
}

/// A card over the page was painted.
#[inline]
pub(crate) fn layer(cv: &Canvas, r: R, radius: f32) {
    if live() {
        let r = cv.on_surface(r).0;
        STAGE.with(|s| {
            let s = &mut *s.borrow_mut();
            let kind = s.next.take().unwrap_or(Kind::Popover);
            // One paint call for each damaged area says the same again.
            if !s.now.iter().any(|l| near(l.r, r)) {
                s.now.push(Layer { kind, r, radius });
            }
        });
    }
}

/// Whether the page painted now is scrolled elsewhere than its pixels, which are at `was`,
/// and `areas` were not all of it.
pub(crate) fn went_on(was: &Pane, areas: &[IRect], s: f32) -> bool {
    STAGE.with(|st| st.borrow().pane(was.view).is_some_and(|p| p.offset != was.offset)) && covered(was.view, areas, s) < 0.999
}

/// The entry of a navigation list that is chosen: another one means another page.
#[inline]
pub fn chosen(cv: &Canvas, r: R) {
    if live() {
        let r = cv.on_surface(r).0;
        STAGE.with(|s| {
            let s = &mut *s.borrow_mut();
            if !s.chosen.iter().any(|c| near(*c, r)) {
                s.chosen.push(r);
            }
        });
    }
}

/// A row of a list.
#[inline]
pub(crate) fn row(cv: &Canvas, r: R) {
    if live() {
        let (r, clip) = cv.on_surface(r);
        if crate::geom::overlaps(r, clip) {
            STAGE.with(|s| {
                let s = &mut *s.borrow_mut();
                if s.rows.len() < 64 && !s.rows.iter().any(|c| near(*c, r)) {
                    s.rows.push(r);
                }
            });
        }
    }
}

/// The page slides by itself: no blend over it.
pub(crate) fn busy() {
    if live() {
        STAGE.with(|s| s.borrow_mut().busy = true);
    }
}

/// How a part of a control goes to a new value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Follow {
    /// From 0 to 1 or back. An app that moves it by itself gives the steps between,
    /// which are taken as they are.
    Flip,
    /// From one place of a strip to another: the page may change with it.
    Place,
    /// An amount that grows (a progress bar): also without anybody acting.
    Amount,
}

/// Where the part of the control in `r` is now, on its way to `to`. Its area is painted
/// again until it is there. `tag` tells apart what may stand at the same place.
pub(crate) fn follow(cv: &Canvas, r: R, tag: u32, to: f32, how: Follow) -> f32 {
    if !live() {
        return to;
    }
    let at = cv.on_surface(r).0;
    let key = (at.0.round() as i32, at.1.round() as i32, tag ^ (at.2.round() as u32) << 16);
    STAGE.with(|s| {
        let s = &mut *s.borrow_mut();
        let acted = s.acted(ACT_PART);
        let Some(i) = s.parts.iter().position(|p| p.key == key) else {
            if s.parts.len() < MAX_PARTS {
                s.parts.push(Part { key, r: at, a: Anim::new(to), told: to, seen: true });
            }
            return to;
        };
        let p = &mut s.parts[i];
        p.seen = true;
        if p.told != to {
            let step = (to - p.told).abs();
            let moves = match how {
                Follow::Flip => acted && step > 0.9,
                Follow::Place => acted,
                Follow::Amount => step >= 0.01,
            };
            p.told = to;
            if how == Follow::Place && acted {
                s.turned = true;
            }
            if moves {
                p.a.to(to, anim::NORMAL, curve());
            } else if (p.a.target() - to).abs() > 1e-6 {
                p.a.set(to);
            }
        }
        p.a.value()
    })
}

/// How far the button in `r` is pressed, 0 to 1. Asked with each paint, so that a
/// press on it can be shown at once.
pub(crate) fn pressed(cv: &Canvas, r: R, hover: f32) -> f32 {
    if !live() {
        return 0.0;
    }
    let at = cv.on_surface(r).0;
    STAGE.with(|s| {
        let s = &mut *s.borrow_mut();
        let known = s.spots.iter().position(|o| near(*o, at));
        match known {
            None if hover > 0.05 => {
                if s.spots.len() >= MAX_SPOTS {
                    s.spots.remove(0);
                }
                s.spots.push(at);
            }
            Some(i) if hover <= 0.05 => _ = s.spots.swap_remove(i),
            _ => {}
        }
        match &s.press {
            Some((p, a)) if near(*p, at) => a.value(),
            _ => 0.0,
        }
    })
}

/// How light a loading block is now: 0 to 1, one quiet wave across the surface each
/// 1.6 s on a rich machine, still elsewhere.
pub(crate) fn shimmer(cv: &Canvas, r: R) -> f32 {
    if !live() || level() != Level::Rich {
        return 0.0;
    }
    let at = cv.on_surface(r).0;
    let key = (at.0.round() as i32, at.1.round() as i32, u32::MAX);
    STAGE.with(|s| {
        let s = &mut *s.borrow_mut();
        // Never there: painted again as long as the block is.
        match s.parts.iter().position(|p| p.key == key) {
            Some(i) => s.parts[i].seen = true,
            None if s.parts.len() < MAX_PARTS => s.parts.push(Part { key, r: at, a: Anim::new(0.0), told: f32::NAN, seen: true }),
            None => {}
        }
    });
    thread_local!(static BORN: Instant = Instant::now());
    let t = anim::now().saturating_duration_since(BORN.with(|b| *b)).as_secs_f32() / 1.6;
    let phase = (t - at.0 / 900.0).rem_euclid(1.0);
    (0.5 - 0.5 * (phase * std::f32::consts::TAU).cos()).powi(2)
}

/// The curve of things that move from one place to another.
fn curve() -> Ease {
    if theme::motion_spring() {
        Ease::Spring
    } else {
        Ease::Glide
    }
}

/// The same place, give or take rounding.
pub(crate) fn near(a: R, b: R) -> bool {
    let n = |x: f32, y: f32| (x - y).abs() < 1.5;
    n(a.0, b.0) && n(a.1, b.1) && n(a.2, b.2) && n(a.3, b.3)
}

/// The part of `r` that `areas` cover, 0 to 1 (areas do not overlap).
fn covered(r: R, areas: &[IRect], s: f32) -> f32 {
    let all = (r.2 * r.3).max(1.0);
    let cut = |a: &IRect| {
        let (ax, ay, aw, ah) = (a.x as f32 / s, a.y as f32 / s, a.w as f32 / s, a.h as f32 / s);
        let w = (r.0 + r.2).min(ax + aw) - r.0.max(ax);
        let h = (r.1 + r.3).min(ay + ah) - r.1.max(ay);
        w.max(0.0) * h.max(0.0)
    };
    areas.iter().map(cut).sum::<f32>() / all
}

/// One layer at two moments: a menu that scrolled, a list that got longer.
fn same_layer(a: &Layer, b: &Layer) -> bool {
    let w = (a.r.0 + a.r.2).min(b.r.0 + b.r.2) - a.r.0.max(b.r.0);
    let h = (a.r.1 + a.r.3).min(b.r.1 + b.r.3) - a.r.1.max(b.r.1);
    a.kind == b.kind && w > 0.0 && h > 0.0 && w * h > 0.5 * (a.r.2 * a.r.3).min(b.r.2 * b.r.3)
}

// ---------- what the runtime tells ----------

impl Stage {
    fn acted(&self, within: Duration) -> bool {
        self.acted.is_some_and(|(t, _)| t.elapsed() < within)
    }

    /// A press at `at` (on the surface). Returns the area to paint again.
    pub(crate) fn press(&mut self, at: (f32, f32)) -> Option<R> {
        self.acted = Some((Instant::now(), Some(at)));
        self.held = true;
        let area = |r: &R| r.2 * r.3;
        let spot = self.spots.iter().filter(|r| inside(**r, at.0, at.1)).min_by(|a, b| area(a).total_cmp(&area(b))).copied()?;
        if level() == Level::Off {
            return None;
        }
        self.press = Some((spot, Anim::new(1.0)));
        Some(spot)
    }

    /// The button came up. Returns the area to paint again.
    pub(crate) fn release(&mut self, at: (f32, f32)) -> Option<R> {
        self.acted = Some((Instant::now(), Some(at)));
        self.let_go()
    }

    /// No button is held any more, or the pointer left with it.
    pub(crate) fn let_go(&mut self) -> Option<R> {
        self.held = false;
        let (r, a) = self.press.as_mut()?;
        a.to(0.0, anim::NORMAL, Ease::Glide);
        Some(*r)
    }

    pub(crate) fn key(&mut self) {
        self.acted = Some((Instant::now(), None));
    }

    /// The wheel: what comes into view was there.
    pub(crate) fn scrolled(&mut self) {
        self.acted = None;
    }

    /// The pointer moved: with the button down things are dragged, not opened.
    pub(crate) fn moved(&mut self, at: (f32, f32)) {
        if !self.held {
            return;
        }
        if let Some((_, Some(from))) = self.acted {
            if (at.0 - from.0).abs() + (at.1 - from.1).abs() > 6.0 {
                self.acted = None;
            }
        }
    }

    pub(crate) fn theme_changed(&mut self) {
        self.theme = true;
    }

    /// Forgets the picture (another size, taken off screen): the next is a first one.
    pub(crate) fn reset(&mut self) {
        let acted = self.acted;
        *self = Stage { acted, ..Stage::default() };
    }

    /// Before a paint: nothing is seen yet.
    pub(crate) fn begin(&mut self) {
        self.now.clear();
        self.chosen.clear();
        self.rows.clear();
        self.panes.clear();
        self.kept = std::mem::take(&mut self.fixed);
        for p in &mut self.parts {
            p.seen = false;
        }
        (self.next, self.busy, self.turned) = (None, false, false);
    }

    /// After a paint of `areas` (device pixels, at `s`) on a surface of `size` logical
    /// pixels: what is to move.
    pub(crate) fn end(&mut self, areas: &[IRect], s: f32, size: (f32, f32)) -> Option<Plan> {
        // An app may leave out what is not in the damaged area: it lies there all the same.
        for f in std::mem::take(&mut self.kept) {
            let r = (f.r.0.max(0.0), f.r.1.max(0.0), (f.r.0 + f.r.2).min(size.0) - f.r.0.max(0.0), (f.r.1 + f.r.3).min(size.1) - f.r.1.max(0.0));
            let gone = r.2 <= 0.0 || r.3 <= 0.0 || covered(r, areas, s) >= 0.999;
            if !gone && self.fixed.len() < 63 && !self.fixed.iter().any(|o| near(o.r, f.r)) {
                self.fixed.push(f);
            }
        }
        let ready = std::mem::replace(&mut self.ready, true);
        let theme = std::mem::take(&mut self.theme);
        let acted = self.acted(ACT);
        let whole = (0.0, 0.0, size.0, size.1);
        let on = |r: R| crate::geom::overlaps(r, whole);
        let shown = |r: R| {
            let c = (r.0.max(0.0), r.1.max(0.0), (r.0 + r.2).min(size.0) - r.0.max(0.0), (r.1 + r.3).min(size.1) - r.1.max(0.0));
            covered(c, areas, s) >= 0.9
        };
        // What is out of the window, all or in part, is never painted there.
        self.parts.retain(|p| p.seen || (on(p.r) && !shown(p.r)));
        let all = areas.iter().map(|a| a.area()).sum::<u64>() as f32 / (s * s * size.0 * size.1).max(1.0);

        // Layers that came and went.
        let (mut came, mut went) = (Vec::new(), Vec::new());
        let mut kept: Vec<Layer> = Vec::with_capacity(self.now.len());
        for l in &self.before {
            if !self.now.iter().any(|n| same_layer(n, l)) {
                if shown(l.r) {
                    went.push(*l);
                } else {
                    kept.push(*l);
                }
            }
        }
        for l in &self.now {
            if !self.before.iter().any(|b| same_layer(b, l)) && on(l.r) && shown(l.r) {
                came.push(*l);
            }
            kept.push(*l);
        }
        self.before = kept;

        // Another page: another entry of the navigation, or of a strip.
        let mut page = self.turned && all > 0.2;
        if all > 0.5 {
            let new = |c: &R| !self.chosen_before.iter().any(|b| near(*b, *c));
            page |= acted && !self.chosen_before.is_empty() && self.chosen.iter().any(new);
            self.chosen_before = std::mem::take(&mut self.chosen);
        }
        let first_rows = all > 0.3 && self.rows_before == 0 && self.rows.len() > 2;
        if all > 0.5 {
            self.rows_before = self.rows.len();
        }

        let level = level();
        if !ready || level == Level::Off {
            return None;
        }
        if theme && all > 0.9 {
            // The switch that did it shows itself, also when the app moves its knob.
            let at = self.acted.filter(|a| a.0.elapsed() < ACT_PART).and_then(|a| a.1);
            let holes = self.parts.iter().filter(|p| p.a.running() || at.is_some_and(|at| inside(p.r, at.0, at.1))).map(|p| p.r).collect();
            return Some(Plan { page: true, slow: true, holes, ..Plan::default() });
        }
        let wants = |l: &Layer| acted || l.kind == Kind::Toast;
        came.retain(wants);
        went.retain(wants);
        let dialog = came.iter().chain(&went).any(|l| matches!(l.kind, Kind::Dialog | Kind::Sheet));
        let plan = |came: Vec<Layer>, went: Vec<Layer>| {
            let from = self.acted.and_then(|a| a.1);
            let one = |l: &Layer, opening: bool| {
                let d = theme::motion_distance();
                let mid = l.r.1 + l.r.3 / 2.0;
                let dy = match l.kind {
                    Kind::Popover if from.is_some_and(|p| p.1 > mid) => d,
                    Kind::Popover => -d,
                    Kind::Dialog => d * 1.5,
                    Kind::Sheet => size.1 - l.r.1,
                    Kind::Toast if mid < size.1 / 2.0 => -d * 1.5,
                    Kind::Toast => d * 1.5,
                };
                // What leaves goes half the way: it is only seen to go.
                let dy = if opening || l.kind == Kind::Sheet { dy } else { dy / 2.0 };
                Mover { r: l.r, radius: l.radius, dy, opening, solid: l.kind == Kind::Sheet, own: true, grow: level == Level::Rich && matches!(l.kind, Kind::Popover | Kind::Dialog), delay: Duration::ZERO }
            };
            Plan { movers: went.iter().map(|l| one(l, false)).chain(came.iter().map(|l| one(l, true))).collect(), veil: dialog, ..Plan::default() }
        };
        // Many at once are the cards of a page.
        if came.len() + went.len() > 3 {
            return Some(Plan { page: true, ..Plan::default() });
        }
        if !came.is_empty() || !went.is_empty() {
            return Some(plan(came, went));
        }
        if self.busy {
            return None;
        }
        if page || (first_rows && level == Level::Rich && self.acted.is_none_or(|a| a.0.elapsed() > ACT)) {
            let mut p = Plan { page: true, holes: self.running(), ..Plan::default() };
            if level == Level::Rich && self.rows.len() > 2 {
                let mut rows = self.rows.clone();
                rows.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
                // The chosen entries' own list stays where it is.
                let nav = |r: &R| self.chosen_before.iter().any(|c| (c.0 - r.0).abs() < 2.0 && (c.2 - r.2).abs() < 2.0);
                p.movers = rows.iter().filter(|r| !nav(r)).enumerate().map(|(i, r)| Mover { r: *r, radius: 0.0, dy: theme::motion_distance(), opening: true, solid: false, own: false, grow: false, delay: (STAGGER * i as u32).min(STAGGER_MOST) }).collect();
            }
            return Some(p);
        }
        None
    }

    pub(crate) fn panes(&self) -> &[Pane] {
        &self.panes
    }

    /// The pane of `view` as it was painted last.
    pub(crate) fn pane(&self, view: R) -> Option<Pane> {
        self.panes.iter().find(|p| near(p.view, view)).copied()
    }

    /// What lies still over `view`; `None` when a menu or a dialog is there, or another
    /// pane that scrolls by itself.
    pub(crate) fn fixed_over(&self, view: R) -> Option<Vec<Fixed>> {
        let meets = |r: R| crate::geom::overlaps(inflate(r, 16.0), view);
        let over = self.before.iter().chain(&self.now).any(|l| matches!(l.kind, Kind::Dialog | Kind::Sheet) || meets(l.r));
        let still = |r: R| crate::slide::covered(&self.fixed, r);
        let other = self.panes.iter().any(|p| !near(p.view, view) && crate::geom::overlaps(p.view, view) && !still(p.view));
        (!over && !other && self.fixed.len() < 64).then(|| self.fixed.clone())
    }

    /// What was in `view` went up by `up`: the parts of its controls with it.
    pub(crate) fn slide(&mut self, view: R, up: f32) {
        let within = |r: &R| inside(view, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0) && !self.fixed.iter().any(|f| inside(f.r, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0));
        for p in self.parts.iter_mut().filter(|p| within(&p.r)) {
            p.r.1 -= up;
            p.key.1 = p.r.1.round() as i32;
        }
        for r in self.spots.iter_mut().chain(self.press.as_mut().map(|p| &mut p.0)).filter(|r| within(r)) {
            r.1 -= up;
        }
    }

    /// How long until the loading blocks take their next step.
    pub(crate) fn glow_in(&self) -> Option<Duration> {
        self.glow.map(|at| at.saturating_duration_since(Instant::now()))
    }

    /// The loading blocks to paint again, when their step is due.
    pub(crate) fn glow(&mut self) -> Vec<R> {
        if self.glow_in() != Some(Duration::ZERO) {
            return Vec::new();
        }
        self.glow = None;
        self.parts.iter().filter(|p| p.told.is_nan()).map(|p| p.r).collect()
    }

    /// The parts that move by themselves: the switch or the strip that was pressed.
    fn running(&self) -> Vec<R> {
        self.parts.iter().filter(|p| p.a.running()).map(|p| p.r).collect()
    }

    /// The areas to paint again for the next frame (logical), none when all is at rest.
    pub(crate) fn moving(&mut self) -> Vec<R> {
        let mut out: Vec<R> = self.parts.iter().filter(|p| p.a.running()).map(|p| inflate(p.r, 2.0)).collect();
        // The light over loading blocks is slow: a few steps a second show it all.
        self.glow = self.parts.iter().any(|p| p.told.is_nan()).then(|| self.glow.unwrap_or_else(|| Instant::now() + GLOW));
        if let Some((r, a)) = &self.press {
            if a.running() {
                out.push(inflate(*r, 1.0));
            } else if a.target() == 0.0 {
                self.press = None;
            }
        }
        out
    }
}

/// What moves after a paint.
#[derive(Default, Debug)]
pub(crate) struct Plan {
    pub movers: Vec<Mover>,
    /// The page goes over to the new one, not only the layers.
    pub page: bool,
    /// The veil comes or goes with the layer.
    pub veil: bool,
    /// Parts that move by themselves.
    pub holes: Vec<R>,
    /// The veil does not fade with its layer (too large for the machine).
    pub still: bool,
    pub slow: bool,
}

/// A layer or a row that comes or goes.
#[derive(Clone, Debug)]
pub(crate) struct Mover {
    r: R,
    radius: f32,
    /// How far from its place it starts or ends.
    dy: f32,
    opening: bool,
    /// Slides in full, without fading.
    solid: bool,
    /// Has a ground of its own (a card), with the page under it.
    own: bool,
    grow: bool,
    delay: Duration,
}

// ---------- the frames ----------

/// A [`Mover`] in device pixels.
struct Body {
    r: (i32, i32, i32, i32),
    /// What rounding takes from each end of the rows near its corners.
    inset: Vec<i32>,
    m: Mover,
    dy: f32,
}

/// A picture that goes over to another one.
pub(crate) struct Turn {
    pub area: IRect,
    /// The pixels on screen when it began, as the buffers have them.
    before: Vec<u8>,
    bodies: Vec<Body>,
    holes: Vec<IRect>,
    /// The color of the veil, premultiplied, and its alpha (0 to 256).
    veil: ([u8; 4], u16),
    still: bool,
    start: Instant,
    enter: Duration,
    leave: Duration,
    pub(crate) end: Instant,
    pub(crate) frames: u32,
}

/// The surface a turn blends on: the finished picture (RGBA) and its size.
pub(crate) struct Ground<'a> {
    pub back: &'a [u8],
    pub w: u32,
    pub h: u32,
    pub abgr: bool,
}

impl Turn {
    /// The turn `plan` asks for on a surface of `w` x `h` device pixels at scale `s`:
    /// the area it needs. `damage` is what was painted.
    pub(crate) fn area(plan: &Plan, damage: &[IRect], s: f32, w: u32, h: u32) -> Option<IRect> {
        let mut area: Option<IRect> = None;
        let mut add = |a: IRect| area = Some(area.map_or(a, |o| o.union(a)));
        if plan.page || plan.veil && !plan.still {
            damage.iter().for_each(|d| add(*d));
        }
        for m in &plan.movers {
            let r = inflate(m.r, HALO);
            let r = if m.solid { r } else { (r.0, r.1 - m.dy.abs(), r.2, r.3 + 2.0 * m.dy.abs()) };
            if let Some(a) = IRect::cover((r.0 * s, r.1 * s, r.2 * s, r.3 * s), w, h) {
                add(a);
            }
        }
        area
    }

    pub(crate) fn new(plan: Plan, area: IRect, before: Vec<u8>, g: &Ground, s: f32, now: Instant) -> Turn {
        // A page that only fades has nothing left to do once it is there.
        let factor = if plan.slow { 1.3 } else if plan.page && plan.movers.is_empty() { 0.8 } else { 1.0 };
        let enter = theme::anim_dur(anim::NORMAL).mul_f32(factor);
        let leave = if plan.page { enter } else { theme::anim_dur(anim::FAST) };
        // The first frame shows something already: a click is answered at once.
        let start = now.checked_sub(Duration::from_millis(12)).unwrap_or(now);
        let bodies: Vec<Body> = plan.movers.into_iter().map(|m| Body::new(m, s)).collect();
        let last = bodies.iter().map(|b| b.m.delay + if b.m.opening { enter } else { leave }).max().unwrap_or(enter).max(if plan.page { enter } else { Duration::ZERO });
        let holes = plan.holes.iter().filter_map(|r| IRect::cover((r.0 * s, r.1 * s, r.2 * s, r.3 * s), g.w, g.h)).collect();
        let mut veil = ([0; 4], 0);
        if plan.veil {
            let c = theme::current().color("control.backdrop").premultiply().to_color_u8();
            let px = if g.abgr { [c.red(), c.green(), c.blue(), c.alpha()] } else { [c.blue(), c.green(), c.red(), c.alpha()] };
            veil = (px, c.alpha() as u16 * 256 / 255);
        }
        Turn { area, before, bodies, holes, veil, still: plan.still, start, enter, leave, end: start + last, frames: 0 }
    }

    /// How long it has run, or ran.
    pub(crate) fn took(&self) -> Duration {
        self.end - self.start
    }

    pub(crate) fn done(&self, now: Instant) -> bool {
        now >= self.end
    }

    /// The narrowest part of `area` that holds every pixel in which `before`, a buffer
    /// of the whole surface, differs from the new picture: the rest stands still.
    pub(crate) fn trim(area: IRect, before: &[u8], g: &Ground) -> Option<IRect> {
        let row = area.w as usize * 4;
        let mut line = Vec::new();
        let (mut top, mut bottom, mut left, mut right) = (None, 0, area.w, 0);
        for j in 0..area.h {
            let o = ((area.y + j) as usize * g.w as usize + area.x as usize) * 4;
            let old = &before[o..o + row];
            let new = g.row(area.x, area.y + j, area.w, &mut line);
            if old == new {
                continue;
            }
            top.get_or_insert(j);
            bottom = j + 1;
            let px = |a: &[u8], b: &[u8]| a != b;
            let (o, n) = (old.as_chunks::<4>().0, new.as_chunks::<4>().0);
            if let Some(i) = o[..left as usize].iter().zip(n).position(|(a, b)| px(a, b)) {
                left = i as u32;
            }
            if let Some(i) = o[right as usize..].iter().zip(&n[right as usize..]).rposition(|(a, b)| px(a, b)) {
                right += i as u32 + 1;
            }
        }
        top.map(|t| IRect { x: area.x + left, y: area.y + t, w: right.max(left + 1) - left, h: bottom - t })
    }

    /// Writes the frame at `now` into `out`, a buffer of the whole surface.
    pub(crate) fn frame(&mut self, now: Instant, g: &Ground, out: &mut [u8]) {
        self.frames += 1;
        let t = now.saturating_duration_since(self.start);
        let part = |delay: Duration, dur: Duration| (t.saturating_sub(delay).as_secs_f32() / dur.as_secs_f32().max(1e-6)).min(1.0);
        let leaves = !self.bodies.is_empty() && self.bodies.iter().all(|b| !b.m.opening);
        // The old picture is gone before the new one is at its place, or two texts
        // would be read through each other.
        let short = if self.bodies.is_empty() { 1.0 } else { FADE };
        let faded = |p: f32| Ease::OutCubic.apply((p / short).min(1.0));
        let k = faded(part(Duration::ZERO, if leaves { self.leave } else { self.enter }));
        // A veil too large to fade is there at once: only the layer moves.
        let k8 = if self.still { 256 } else { (k * 256.0).round() as u16 };
        let a = self.area;
        // Where each body is in this frame: how strong, how far, how large.
        let at: Vec<(u16, f32, f32)> = self
            .bodies
            .iter()
            .map(|b| {
                let p = part(b.m.delay, if b.m.opening { self.enter } else { self.leave });
                // 1 when it is at its place.
                let (here, fade) = if b.m.opening {
                    (curve_at(b.m.solid, p), faded(p))
                } else {
                    let v = 1.0 - Ease::InCubic.apply(p);
                    (v, if b.m.solid { 1.0 } else { 1.0 - faded(p) })
                };
                let fade = if b.m.solid { 1.0 } else { fade };
                let grow = if b.m.grow { GROW + (1.0 - GROW) * here } else { 1.0 };
                ((fade * 256.0).round() as u16, b.dy * (1.0 - here), grow)
            })
            .collect();
        let (mut line, mut spare, mut rows) = (Vec::new(), Vec::new(), [Vec::new(), Vec::new()]);
        let stride = g.w as usize * 4;
        let row = a.w as usize * 4;
        for j in 0..a.h {
            let y = (a.y + j) as i32;
            let o = y as usize * stride + a.x as usize * 4;
            let dst = &mut out[o..o + row];
            let old = &self.before[j as usize * row..(j as usize + 1) * row];
            let new = g.row(a.x, a.y + j, a.w, &mut line);
            lerp(dst, old, new, k8);
            for (b, &(fade, dy, grow)) in self.bodies.iter().zip(&at) {
                let (x0, x1) = (a.x as i32, (a.x + a.w) as i32);
                if b.m.own {
                    // The page where the layer is not yet, or not any more.
                    if let Some((l, r)) = b.span(y, x0, x1) {
                        let (i, n) = ((l - x0) as usize * 4, (r - x0) as usize * 4);
                        let (page, v) = if b.m.opening { (&old[i..n], k8) } else { (&new[i..n], 256 - k8) };
                        dim(&mut dst[i..n], page, self.veil, v);
                    }
                }
                let page = if b.m.opening { old } else { new };
                let veil = if !b.m.own { 0 } else if b.m.opening { k8 } else { 256 - k8 };
                if grow == 1.0 {
                    let dy = dy.round() as i32;
                    let Some((l, r)) = b.span(y - dy, x0, x1) else { continue };
                    let (i, n) = ((l - x0) as usize * 4, (r - x0) as usize * 4);
                    let from = y - dy;
                    let src: &[u8] = if b.m.opening {
                        if from < 0 || from >= g.h as i32 {
                            continue;
                        }
                        g.row(l as u32, from as u32, (r - l) as u32, &mut spare)
                    } else {
                        let k = from - a.y as i32;
                        if k < 0 || k >= a.h as i32 {
                            continue;
                        }
                        &self.before[k as usize * row + i..k as usize * row + n]
                    };
                    if fade >= 256 {
                        dst[i..n].copy_from_slice(src);
                    } else {
                        over(&mut dst[i..n], &page[i..n], src, self.veil, veil, fade);
                    }
                } else {
                    let src = if b.m.opening { Source { px: g.back, stride, x: 0, y: 0, w: g.w as i32, h: g.h as i32, swap: !g.abgr } } else { Source { px: &self.before, stride: row, x: a.x as i32, y: a.y as i32, w: a.w as i32, h: a.h as i32, swap: false } };
                    b.grown(y, (x0, x1), dy, grow, &src, &mut rows, |i, n, px| over(&mut dst[i..n], &page[i..n], px, self.veil, veil, fade));
                }
            }
        }
        for h in &self.holes {
            let (x0, x1) = (h.x.max(a.x), (h.x + h.w).min(a.x + a.w));
            for y in h.y.max(a.y)..(h.y + h.h).min(a.y + a.h) {
                if x1 > x0 {
                    let o = y as usize * stride + x0 as usize * 4;
                    out[o..o + (x1 - x0) as usize * 4].copy_from_slice(g.row(x0, y, x1 - x0, &mut line));
                }
            }
        }
    }
}

/// The part of a layer's time in which it fades: the rest only moves.
const FADE: f32 = 0.65;

/// Where a layer that comes is at part `p` of its time.
fn curve_at(solid: bool, p: f32) -> f32 {
    // A sheet that overshot would show what is under its edge.
    if solid {
        Ease::Glide.apply(p)
    } else {
        curve().apply(p)
    }
}

impl Body {
    fn new(m: Mover, s: f32) -> Body {
        let d = |v: f32| (v * s).round() as i32;
        let r = (d(m.r.0), d(m.r.1), d(m.r.0 + m.r.2), d(m.r.1 + m.r.3));
        let rad = (m.radius * s).min((r.3 - r.1) as f32 / 2.0).max(0.0);
        // The pixels rounding cuts through belong to the edge, which stays in place.
        let inset = (0..rad.ceil() as i32).map(|i| (rad - (rad * rad - (rad - i as f32).powi(2)).max(0.0).sqrt()).ceil() as i32).collect();
        Body { r, inset, dy: m.dy * s, m }
    }

    /// The pixels of row `y` inside its rounded shape, cut to `x0..x1`.
    fn span(&self, y: i32, x0: i32, x1: i32) -> Option<(i32, i32)> {
        let (l, t, r, b) = self.r;
        if y < t || y >= b {
            return None;
        }
        let e = (y - t).min(b - 1 - y) as usize;
        let i = self.inset.get(e).copied().unwrap_or(0);
        let (l, r) = ((l + i).max(x0), (r - i).min(x1));
        (r > l).then_some((l, r))
    }

    /// Row `y` of the body drawn smaller (`grow` under 1) around its middle and moved by
    /// `dy`: hands over the span it covers, from `cut.0`, and its pixels.
    #[allow(clippy::too_many_arguments)]
    fn grown(&self, y: i32, cut: (i32, i32), dy: f32, grow: f32, src: &Source, px: &mut [Vec<u8>; 2], put: impl FnOnce(usize, usize, &[u8])) {
        let (l, t, r, b) = self.r;
        let (cx, cy) = ((l + r) as f32 / 2.0, (t + b) as f32 / 2.0);
        let sy = cy + (y as f32 + 0.5 - cy - dy) / grow - 0.5;
        let Some((sl, sr)) = self.span(sy.round() as i32, i32::MIN / 4, i32::MAX / 4) else { return };
        let to = |x: i32| cx + (x as f32 - cx) * grow;
        let (x0, x1) = ((to(sl).ceil() as i32).max(cut.0), (to(sr).floor() as i32).min(cut.1));
        if x1 <= x0 {
            return;
        }
        // The two rows this one lies between make one, and each run of it lies between
        // that row and the same moved by a pixel. The place between the two changes by
        // a hundredth a pixel, so a run may share it, and runs are fast to blend.
        let step = (65536.0 / grow) as i64;
        let fx = ((cx + (x0 as f32 + 0.5 - cx) / grow - 0.5) as f64 * 65536.0) as i64;
        let n = (x1 - x0) as i64;
        let first = (fx >> 16) as i32 - 1;
        let count = ((fx + step * n) >> 16) as i32 - first + 2 * RUN as i32;
        let [line, out] = px;
        src.line(first, count as usize, sy, line, out);
        out.resize(n as usize * 4, 0);
        for (i, o) in out.chunks_mut(RUN * 4).enumerate() {
            let mid = fx + step * (i * RUN + RUN / 2) as i64;
            let from = ((mid >> 16) as i32 - first) as usize - RUN / 2;
            let u = ((mid >> 8) & 255) as u16;
            let m = o.len();
            lerp(o, &line[from * 4..from * 4 + m], &line[from * 4 + 4..from * 4 + 4 + m], u);
        }
        put((x0 - cut.0) as usize * 4, (x1 - cut.0) as usize * 4, out);
    }
}

/// Pixels of a grown row that share their place between two pixels.
const RUN: usize = 8;

/// Pixels to take a picture from.
struct Source<'a> {
    px: &'a [u8],
    stride: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    /// Red and blue change places on the way.
    swap: bool,
}

impl Source<'_> {
    /// `n` pixels from `x` at height `y`, between two rows; its edges go on outside.
    fn line(&self, x: i32, n: usize, y: f32, out: &mut Vec<u8>, spare: &mut Vec<u8>) {
        let row = |y: i32| (y - self.y).clamp(0, self.h - 1) as usize * self.stride;
        let (top, v) = (y.floor(), ((y - y.floor()) * 256.0) as u16);
        let (a, b) = (row(top as i32), row(top as i32 + 1));
        let (l, r) = ((x - self.x).clamp(0, self.w - 1), (x + n as i32 - self.x).clamp(1, self.w));
        let l = l.min(r - 1);
        let (i, m) = (l as usize * 4, (r - l) as usize * 4);
        // Where the picture's own pixels begin in the line.
        let at = ((l - (x - self.x)).max(0) as usize).min(n - 1) * 4;
        let m = m.min(n * 4 - at);
        out.resize(n * 4, 0);
        let blend = |to: &mut [u8]| lerp(to, &self.px[a + i..a + i + m], &self.px[b + i..b + i + m], v);
        if self.swap {
            spare.resize(m, 0);
            blend(spare);
            crate::surface::swizzle(spare, &mut out[at..at + m]);
        } else {
            blend(&mut out[at..at + m]);
        }
        let px = |o: &[u8], k: usize| [o[k], o[k + 1], o[k + 2], o[k + 3]];
        let (first, last) = (px(out, at), px(out, at + m - 4));
        out[..at].as_chunks_mut::<4>().0.fill(first);
        out[at + m..].as_chunks_mut::<4>().0.fill(last);
    }
}

impl Ground<'_> {
    /// `n` pixels of the finished picture from (`x`, `y`), in the buffers' order.
    fn row<'b>(&'b self, x: u32, y: u32, n: u32, line: &'b mut Vec<u8>) -> &'b [u8] {
        let o = (y as usize * self.w as usize + x as usize) * 4;
        let src = &self.back[o..o + n as usize * 4];
        if self.abgr {
            return src;
        }
        line.resize(src.len(), 0);
        crate::surface::swizzle(src, line);
        line
    }
}

/// `a` going over to `b`: `k` from 0 to 256. Bytes that are equal stay as they are.
#[inline]
fn lerp(out: &mut [u8], a: &[u8], b: &[u8], k: u16) {
    let j = 256 - k;
    for ((o, a), b) in out.iter_mut().zip(a).zip(b) {
        *o = ((*a as u16 * j + *b as u16 * k + 128) >> 8) as u8;
    }
}

/// How much is left of what is under a veil at `v` of its strength, 0 to 256.
#[inline]
fn left(veil: ([u8; 4], u16), v: u16) -> u16 {
    256 - ((veil.1 as u32 * v as u32) >> 8) as u16
}

/// `page` under a veil at `v` (0 to 256) of its strength.
#[inline]
fn dim(out: &mut [u8], page: &[u8], veil: ([u8; 4], u16), v: u16) {
    if veil.1 == 0 || v == 0 {
        return out.copy_from_slice(page);
    }
    let j = left(veil, v);
    let add = veil.0.map(|c| (c as u32 * v as u32) as u16);
    for (o, p) in out.as_chunks_mut::<4>().0.iter_mut().zip(page.as_chunks::<4>().0) {
        for c in 0..4 {
            o[c] = ((p[c] as u32 * j as u32 + add[c] as u32 + 128) >> 8).min(255) as u8;
        }
    }
}

/// `src` at strength `k` over `page` under its veil.
#[inline]
fn over(out: &mut [u8], page: &[u8], src: &[u8], veil: ([u8; 4], u16), v: u16, k: u16) {
    if veil.1 == 0 || v == 0 {
        return lerp(out, page, src, k);
    }
    let j = left(veil, v);
    let add = veil.0.map(|c| (c as u32 * v as u32) as u16);
    for ((o, p), s) in out.as_chunks_mut::<4>().0.iter_mut().zip(page.as_chunks::<4>().0).zip(src.as_chunks::<4>().0) {
        for c in 0..4 {
            let p = ((p[c] as u32 * j as u32 + add[c] as u32 + 128) >> 8).min(255);
            o[c] = ((p * (256 - k as u32) + s[c] as u32 * k as u32 + 128) >> 8) as u8;
        }
    }
}

// ---------- keeping the rate ----------

/// How large a motion this machine can keep up with, learned while it runs.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Budget {
    /// Pixels a frame of a motion may blend.
    pub most: u64,
}

impl Default for Budget {
    fn default() -> Budget {
        // The netbook begins with what it blends in half a frame.
        Budget { most: if crate::machine::is_slow() { 700_000 } else { u64::MAX } }
    }
}

/// Smaller than this always moves: a menu.
const LEAST: u64 = 60_000;
/// Frames a motion should show each second, at least.
const RATE: f32 = 18.0;

impl Budget {
    /// A motion of `area` pixels ended after `frames` frames in `took`.
    pub(crate) fn learn(&mut self, area: u64, frames: u32, took: Duration) {
        let rate = frames as f32 / took.as_secs_f32().max(0.05);
        if rate < RATE {
            self.most = (area / 2).max(LEAST);
        } else if self.most < u64::MAX && area * 2 > self.most {
            self.most = self.most.saturating_mul(2);
        }
    }

    /// Whether `area` can move. One that cannot lets the next a little more, so that a
    /// machine that was only busy for a while gets its motion back.
    pub(crate) fn allows(&mut self, area: u64) -> bool {
        if area <= self.most.max(LEAST) {
            return true;
        }
        self.most = self.most.saturating_add(self.most / 8);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{feedback, overlay, widgets, Text};
    use resvg::tiny_skia::Pixmap;

    const W: u32 = 400;
    const H: u32 = 300;
    const WHOLE: IRect = IRect { x: 0, y: 0, w: W, h: H };

    /// Paints with the stage in place, as a surface does, and gives what is to move.
    fn paint(stage: &mut Stage, areas: &[IRect], draw: impl Fn(&mut Canvas)) -> (Option<Plan>, Vec<u8>) {
        let mut pm = Pixmap::new(W, H).unwrap();
        stage.begin();
        enter(stage);
        draw(&mut Canvas::new(pm.as_mut(), 0, 0, W, H));
        leave(stage);
        (stage.end(areas, 1.0, (W as f32, H as f32)), pm.take())
    }

    fn page(cv: &mut Canvas) {
        cv.fill(crate::rgba(30, 40, 60, 1.0));
    }

    const MENU: R = (100.0, 60.0, 120.0, 90.0);

    fn menu(cv: &mut Canvas) {
        page(cv);
        widgets::card(cv, MENU, 10.0, crate::rgba(200, 100, 50, 1.0));
    }

    fn ground(back: &[u8]) -> Ground<'_> {
        Ground { back, w: W, h: H, abgr: true }
    }

    fn cut(px: &[u8], a: IRect) -> Vec<u8> {
        (a.y..a.y + a.h).flat_map(|y| px[((y * W + a.x) * 4) as usize..((y * W + a.x + a.w) * 4) as usize].to_vec()).collect()
    }

    fn turn(plan: Plan, before: &[u8], after: &[u8], now: Instant) -> Turn {
        let area = Turn::area(&plan, &[WHOLE], 1.0, W, H).unwrap();
        Turn::new(plan, area, cut(before, area), &ground(after), 1.0, now)
    }

    #[test]
    fn a_menu_moves_only_when_somebody_opened_it() {
        let mut s = Stage::default();
        // On the first picture: it is just there.
        assert!(paint(&mut s, &[WHOLE], menu).0.is_none());
        assert!(paint(&mut s, &[WHOLE], page).0.is_none(), "nobody acted");
        assert!(paint(&mut s, &[WHOLE], menu).0.is_none(), "nobody acted");
        s.press((150.0, 40.0));
        let p = paint(&mut s, &[WHOLE], page).0.expect("it closes");
        assert!(p.movers.len() == 1 && !p.movers[0].opening);
        let p = paint(&mut s, &[WHOLE], menu).0.expect("it opens");
        assert!(p.movers[0].opening && p.movers[0].dy < 0.0, "from the press above it");
        // The same menu once more, a little longer.
        assert!(paint(&mut s, &[WHOLE], |cv| { page(cv); widgets::card(cv, (100.0, 60.0, 120.0, 110.0), 10.0, crate::rgba(0, 0, 0, 1.0)) }).0.is_none());
    }

    #[test]
    fn a_paint_elsewhere_does_not_close_a_menu() {
        let mut s = Stage::default();
        paint(&mut s, &[WHOLE], menu);
        s.press((10.0, 10.0));
        // The app leaves out what is not in the damaged area.
        assert!(paint(&mut s, &[IRect { x: 0, y: 0, w: 40, h: 40 }], page).0.is_none());
        assert!(paint(&mut s, &[WHOLE], menu).0.is_none(), "it was there all along");
    }

    #[test]
    fn what_lies_over_a_page_is_known_when_it_was_not_painted() {
        let mut s = Stage::default();
        let bar = (0.0, 100.0, 200.0, 40.0);
        let over = |s: &Stage| s.fixed.iter().filter(|f| near(f.r, bar)).count();
        paint(&mut s, &[WHOLE], |cv| fixed(Fixed { r: cv.on_surface(bar).0, solid: false }));
        let up = IRect { x: 0, y: 0, w: 40, h: 40 };
        paint(&mut s, &[up], page);
        paint(&mut s, &[up], page);
        assert_eq!(over(&s), 1);
        paint(&mut s, &[WHOLE], page);
        assert_eq!(over(&s), 0, "it is gone");
    }

    #[test]
    fn what_scrolls_by_and_what_is_dragged_does_not_open() {
        let mut s = Stage::default();
        paint(&mut s, &[WHOLE], page);
        s.press((150.0, 40.0));
        s.scrolled();
        assert!(paint(&mut s, &[WHOLE], menu).0.is_none());
        paint(&mut s, &[WHOLE], page);
        s.press((150.0, 40.0));
        s.moved((190.0, 90.0));
        assert!(paint(&mut s, &[WHOLE], menu).0.is_none());
    }

    #[test]
    fn a_message_comes_from_its_edge_with_nobody_asking() {
        let text = std::cell::RefCell::new(Text::new());
        let mut toast = feedback::Toast::default();
        let mut s = Stage::default();
        paint(&mut s, &[WHOLE], page);
        toast.show("Saved".into(), false);
        toast.place(&text.borrow(), W as f32, H as f32);
        let p = paint(&mut s, &[WHOLE], |cv| { page(cv); toast.paint(cv, &mut text.borrow_mut()) }).0.expect("it comes");
        assert!(p.movers[0].dy > 0.0, "from below");
    }

    #[test]
    fn a_dialog_brings_its_veil() {
        let mut s = Stage::default();
        paint(&mut s, &[WHOLE], page);
        s.key();
        let p = paint(&mut s, &[WHOLE], |cv| { overlay::veil(cv, (0.0, 0.0, W as f32, H as f32)); widgets::card(cv, MENU, 16.0, crate::rgba(0, 0, 0, 1.0)) }).0.unwrap();
        assert!(p.veil);
        assert_eq!(Turn::area(&p, &[WHOLE], 1.0, W, H), Some(WHOLE));
        // Too large for the machine: the card alone.
        let p = Plan { still: true, ..p };
        assert!(Turn::area(&p, &[WHOLE], 1.0, W, H).unwrap().area() < WHOLE.area() / 3);
    }

    #[test]
    fn the_first_frame_is_near_the_old_picture_and_the_last_near_the_new() {
        let mut s = Stage::default();
        let (_, before) = paint(&mut s, &[WHOLE], page);
        s.press((150.0, 40.0));
        let (plan, after) = paint(&mut s, &[WHOLE], menu);
        let now = Instant::now();
        let mut t = turn(plan.unwrap(), &before, &after, now);
        assert!(!t.done(now) && t.done(now + Duration::from_millis(400)));
        let far = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| (*a as i64 - *b as i64).abs()).sum::<i64>();
        let whole = far(&before, &after);
        let mut last = i64::MAX;
        for ms in [0u64, 40, 90, 140, 167] {
            let mut out = before.clone();
            t.frame(now + Duration::from_millis(ms), &ground(&after), &mut out);
            let d = far(&out, &after);
            assert!(d <= last, "{ms} ms goes away from the end: {d} after {last}");
            last = d;
            // Nothing outside its area is touched.
            assert_eq!(out[..(40 * W * 4) as usize], before[..(40 * W * 4) as usize]);
        }
        assert!(last * 50 < whole, "no jump at the end: {last} of {whole}");
    }

    #[test]
    fn a_motion_cut_short_starts_from_what_is_shown() {
        let mut s = Stage::default();
        let (_, before) = paint(&mut s, &[WHOLE], page);
        s.press((150.0, 40.0));
        let (plan, after) = paint(&mut s, &[WHOLE], menu);
        let now = Instant::now();
        let mut shown = before.clone();
        turn(plan.unwrap(), &before, &after, now).frame(now + Duration::from_millis(30), &ground(&after), &mut shown);
        // Closed again while it opens: the pixels on screen are where it goes from.
        let (plan, gone) = paint(&mut s, &[WHOLE], page);
        let mut out = shown.clone();
        let mut back = turn(plan.unwrap(), &shown, &gone, now);
        back.frame(now, &ground(&gone), &mut out);
        let most = out.iter().zip(&shown).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(most < 110, "it jumps by {most}");
        assert_eq!(gone, before);
    }

    #[test]
    fn growing_ends_at_its_size() {
        let m = Mover { r: MENU, radius: 10.0, dy: 0.0, opening: true, solid: false, own: true, grow: true, delay: Duration::ZERO };
        let b = Body::new(m, 1.0);
        let mut pm = Pixmap::new(W, H).unwrap();
        menu(&mut Canvas::new(pm.as_mut(), 0, 0, W, H));
        let src = Source { px: pm.data(), stride: W as usize * 4, x: 0, y: 0, w: W as i32, h: H as i32, swap: false };
        let (mut px, mut span) = ([Vec::new(), Vec::new()], (0, 0));
        b.grown(100, (0, W as i32), 0.0, 1.0, &src, &mut px, |i, n, _| span = (i / 4, n / 4));
        assert_eq!(span, (100, 220));
        // Whole pixels at full size: the picture itself.
        assert_eq!(px[1], pm.data()[((100 * W + 100) * 4) as usize..((100 * W + 220) * 4) as usize]);
        b.grown(100, (0, W as i32), 0.0, 0.985, &src, &mut px, |i, n, _| span = (i / 4, n / 4));
        assert!(span.0 > 100 && span.1 < 220);
    }

    #[test]
    fn what_grows_is_sampled_where_it_belongs() {
        // Red says the column, green the row.
        let px: Vec<u8> = (0..200u32).flat_map(|y| (0..240u32).flat_map(move |x| [x as u8, y as u8, 0, 255])).collect();
        let m = Mover { r: (0.0, 0.0, 240.0, 200.0), radius: 0.0, dy: 0.0, opening: true, solid: false, own: true, grow: true, delay: Duration::ZERO };
        let b = Body::new(m, 1.0);
        for swap in [false, true] {
            let src = Source { px: &px, stride: 240 * 4, x: 0, y: 0, w: 240, h: 200, swap };
            for (grow, y) in [(0.985, 3), (0.985, 100), (0.997, 150), (1.004, 199)] {
                let mut rows = [Vec::new(), Vec::new()];
                b.grown(y, (0, 240), 0.0, grow, &src, &mut rows, |i, n, got| {
                    assert_eq!(got.len(), n - i);
                    for (k, c) in got.as_chunks::<4>().0.iter().enumerate() {
                        let x = (i / 4 + k) as f32;
                        let want = |v: f32, mid: f32, most: f32| (mid + (v + 0.5 - mid) / grow - 0.5).clamp(0.0, most);
                        let (red, green) = if swap { (c[2], c[1]) } else { (c[0], c[1]) };
                        assert!((red as f32 - want(x, 120.0, 239.0)).abs() <= 1.1, "{grow} {x}: {red}");
                        assert!((green as f32 - want(y as f32, 100.0, 199.0)).abs() <= 1.1, "{grow} {y}: {green}");
                    }
                });
            }
        }
    }

    #[test]
    fn a_switch_slides_and_then_rests() {
        let mut s = Stage::default();
        let sw = |on: f32| move |cv: &mut Canvas| widgets::switch(cv, 20.0, 20.0, on);
        let (_, off) = paint(&mut s, &[WHOLE], sw(0.0));
        assert!(s.moving().is_empty(), "at rest nothing is painted again");
        s.press((30.0, 30.0));
        let (_, first) = paint(&mut s, &[WHOLE], sw(1.0));
        assert_eq!(s.moving().len(), 1);
        let moved = first.iter().zip(&off).filter(|(a, b)| a.abs_diff(**b) > 40).count();
        assert!(moved < 80, "it starts where it was: {moved} bytes differ");
        std::thread::sleep(Duration::from_millis(220));
        let (_, done) = paint(&mut s, &[WHOLE], sw(1.0));
        assert!(s.moving().is_empty());
        // Where it stands with no motion at all.
        let mut pm = Pixmap::new(W, H).unwrap();
        widgets::switch(&mut Canvas::new(pm.as_mut(), 0, 0, W, H), 20.0, 20.0, 1.0);
        assert_eq!(done, pm.take());
    }

    #[test]
    fn a_switch_the_app_moves_goes_as_the_app_says() {
        let mut s = Stage::default();
        let sw = |t: f32| move |cv: &mut Canvas| widgets::switch(cv, 20.0, 20.0, t);
        paint(&mut s, &[WHOLE], sw(0.0));
        s.press((30.0, 30.0));
        for t in [0.2, 0.6, 1.0] {
            paint(&mut s, &[WHOLE], sw(t));
            assert!(s.moving().is_empty());
        }
    }

    #[test]
    fn a_press_shows_at_once() {
        let mut s = Stage::default();
        let text = std::cell::RefCell::new(Text::new());
        let r = (20.0, 20.0, 80.0, 30.0);
        let b = |cv: &mut Canvas| widgets::button(cv, &mut text.borrow_mut(), r, "Go", widgets::ButtonKind::Secondary, 1.0);
        let (_, rest) = paint(&mut s, &[WHOLE], b);
        assert!(s.press((200.0, 200.0)).is_none(), "beside it");
        assert!(s.press((30.0, 30.0)).is_some());
        assert_ne!(paint(&mut s, &[WHOLE], b).1, rest);
        s.release((30.0, 30.0));
        assert_eq!(s.moving().len(), 1);
        std::thread::sleep(Duration::from_millis(220));
        assert_eq!(paint(&mut s, &[WHOLE], b).1, rest);
        assert!(s.moving().is_empty());
    }

    #[test]
    fn reduced_motion_turns_all_of_it_off() {
        let old = theme::current();
        theme::test_set(r#"{"style": {"reduced_motion": true}}"#);
        assert_eq!(level(), Level::Off);
        let mut a = Anim::new(0.0);
        a.to(1.0, anim::SLOW, Ease::Glide);
        assert!(!a.running() && a.value() == 1.0);
        let mut s = Stage::default();
        paint(&mut s, &[WHOLE], |cv| widgets::switch(cv, 20.0, 20.0, 0.0));
        s.press((150.0, 40.0));
        assert!(paint(&mut s, &[WHOLE], |cv| { menu(cv); widgets::switch(cv, 20.0, 20.0, 1.0) }).0.is_none());
        assert!(s.moving().is_empty());
        theme::test_put(old);
    }

    #[test]
    fn loading_blocks_step_a_few_times_a_second_and_then_rest() {
        let mut s = Stage::default();
        s.parts.push(Part { key: (0, 0, u32::MAX), r: MENU, a: Anim::new(0.0), told: f32::NAN, seen: true });
        assert!(s.moving().is_empty(), "no frame of its own");
        assert!(s.glow_in().is_some_and(|d| d > Duration::ZERO && d <= GLOW));
        assert!(s.glow().is_empty(), "not yet");
        s.glow = Some(Instant::now());
        assert_eq!(s.glow(), vec![MENU]);
        assert!(s.glow_in().is_none(), "the next step is told by the paint");
        // They are gone: what came is painted over them.
        paint(&mut s, &[WHOLE], page);
        s.moving();
        assert!(s.glow_in().is_none());
    }

    #[test]
    fn the_switch_that_changes_the_theme_is_not_faded() {
        let mut s = Stage::default();
        let look = |cv: &mut Canvas| {
            widgets::switch(cv, 20.0, 20.0, 0.0);
            widgets::switch(cv, 20.0, 80.0, 0.0);
        };
        paint(&mut s, &[WHOLE], look);
        s.press((30.0, 30.0));
        s.theme_changed();
        let plan = paint(&mut s, &[WHOLE], look).0.unwrap();
        assert_eq!(plan.holes.len(), 1);
        assert!(plan.slow && plan.holes[0].1 < 60.0);
    }

    #[test]
    fn a_page_moves_only_where_it_changed() {
        let a = vec![7u8; (W * H * 4) as usize];
        let mut b = a.clone();
        b[((50 * W + 60) * 4) as usize] = 9;
        b[((70 * W + 90) * 4) as usize] = 9;
        assert_eq!(Turn::trim(WHOLE, &a, &ground(&b)), Some(IRect { x: 60, y: 50, w: 31, h: 21 }));
        assert_eq!(Turn::trim(WHOLE, &a, &ground(&a)), None);
    }

    #[test]
    fn a_machine_that_falls_behind_gets_smaller_motions_and_comes_back() {
        let mut b = Budget { most: u64::MAX };
        let ms = Duration::from_millis;
        assert!(b.allows(6_000_000));
        b.learn(6_000_000, 2, ms(180));
        assert!(!b.allows(6_000_000) && b.allows(1_000_000), "{b:?}");
        for _ in 0..4 {
            b.learn(1_000_000, 1, ms(180));
        }
        assert!(b.allows(LEAST), "a menu always moves");
        let tries = (0..200).take_while(|_| !b.allows(6_000_000)).count();
        assert!(tries < 100, "{tries}");
    }

    #[test]
    fn blending_ends_exactly() {
        let (a, b): (Vec<u8>, Vec<u8>) = ((0..=255).collect(), (0..=255).rev().collect());
        let mut out = vec![0; 256];
        lerp(&mut out, &a, &b, 256);
        assert_eq!(out, b);
        lerp(&mut out, &a, &b, 0);
        assert_eq!(out, a);
        lerp(&mut out, &a, &a, 77);
        assert_eq!(out, a);
    }
}
