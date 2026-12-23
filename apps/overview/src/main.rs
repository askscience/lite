//! lite-overview: the open windows at a glance, over the user's own background.
//!
//! Super+Tab or three fingers up: every window of the workspace flies from its place
//! on the desktop to a place where all of it is seen, as large as they all fit; the
//! workspaces are a row of small desktops under them. A click goes to a window or to a
//! workspace, a drag moves a window to another one or to a new one, the cross closes
//! it, typing searches titles and apps on every workspace, and the arrows and Enter do
//! it all from the keyboard. Each screen shows its own workspaces.
//!
//! The pictures are the windows themselves ([`live`]), also covered ones and those on
//! other workspaces; where the compositor cannot take a single window they are the
//! last seen of it ([`grab`]), else a card with the app's icon. Motion is the
//! compositor's work ([`view`]); on a machine without a GPU the same picture is
//! painted once and only fades in.
//!
//! It asks sway for the windows when it opens and follows its events only while it is
//! open; closed it does nothing (but for the last pictures, see [`grab::Kept`]). Not
//! started with the session: the first `lite-overview open` starts it.
//!
//! Messages: `open`, `close`, `toggle`, and the gesture's `down` (closes, or hands
//! the swipe to the launcher).

mod grab;
mod ground;
mod live;
mod plan;
mod view;

use std::os::fd::{AsFd, BorrowedFd};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use lite_core::sway::{self, Desk, Ipc};
use lite_core::{bus, theme::BAR_H};
use lite_ui::anim::{Anim, Ease, FAST, NORMAL};
use lite_ui::app::{self, App, Cx, Id, KeyboardInteractivity, LayerSpec, Pointer, BTN_LEFT, BTN_MIDDLE};
use lite_ui::field::{self, FieldEvent};
use lite_ui::i18n;
use lite_ui::sprites::Stage;
use lite_ui::{glass, keys, Canvas, Key, Text};

use ground::{Ground, Look};
use view::{Apps, Hit, Screen, Setup, Target};

/// How far the pointer moves before a press becomes a drag.
const SLOP: f32 = 6.0;
/// The flight from the desktop, and back.
const FLY: Duration = Duration::from_millis(300);
const LAND: Duration = Duration::from_millis(260);
/// How long an opening waits for the windows' pictures: they come sharp a moment
/// later than this, never later than the hand expects an answer.
const PATIENCE: Duration = Duration::from_millis(90);
/// How long an opening without flights waits for a wallpaper seen for the first time.
const FIRST: Duration = Duration::from_millis(200);
/// A copy of the screen that took longer than this is not worth its wait: this
/// machine then keeps no pictures of windows it does not show.
const SLOW: Duration = Duration::from_millis(120);
/// The desktop is still this long before its windows are kept.
const STILL: Duration = Duration::from_millis(800);
/// Three flights whose frames take longer than this on the average are the last ones.
const SMOOTH: Duration = Duration::from_millis(45);
/// The same for the fade that is left then.
const FADE: Duration = Duration::from_millis(33);
/// After this many openings without motion it is tried again.
const AGAIN: u8 = 20;
/// The scrolling that makes a step to the next workspace, and the rest after it.
const WHEEL: f32 = 40.0;
const NOTCH: f32 = 14.0;
const WHEEL_REST: Duration = Duration::from_millis(260);

/// What the overview is doing.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Shut,
    /// The surfaces are there, unseen; the pictures come until then.
    Waiting(Instant),
    Open,
    Closing,
}

/// The screens being copied ([`grab::windows`]).
struct Copying {
    got: Receiver<grab::Got>,
    since: Instant,
    /// The copies are made; what is left is making the pictures small.
    copied: bool,
}

struct Overview {
    text: Text,
    apps: Apps,
    screens: Vec<Screen>,
    phase: Phase,
    open: Anim,
    ipc: Option<Ipc>,
    live: Option<live::Live>,
    /// The compositor takes single windows (`None`: not tried yet).
    can_take: Option<bool>,
    /// They are taken once the first frame is painted.
    live_later: bool,
    kept: grab::Kept,
    /// The screen is copied for pictures ([`SLOW`]).
    copies: bool,
    /// The screen waits to be copied until the pointer is out of the picture
    /// ([`painted_pointer`]); whether it is over the overview's surface yet.
    to_copy: Option<Vec<Desk>>,
    entered: bool,
    nudged: bool,
    copying: Option<Copying>,
    /// When to keep the desktop's windows, while closed.
    keep_at: Option<Instant>,
    /// The backgrounds on their way, by the surface they are for.
    grounds: Vec<(Id, Receiver<Ground>)>,
    /// Flights are not smooth here: everything is painted at rest.
    plain: bool,
    /// Not even the fade is smooth: it opens and closes at once.
    still: bool,
    slow: u8,
    /// Openings left before motion is tried again, where it was given up.
    again: u8,
    painted: bool,
    /// When it was asked to open, and the frames of the flight.
    asked: Instant,
    frames: (u32, Option<Instant>),
    wheel: (f32, Option<Instant>),
    /// The workspaces' numbers on every screen.
    used: Vec<i32>,
}

/// The lowest free workspace number, 1 to 9.
fn free_number(used: &[i32]) -> Option<i32> {
    (1..=9).find(|n| !used.contains(n))
}

/// `workspace ...` for sway, by number or by name.
fn workspace_command(d: &Desk) -> String {
    if d.num > 0 {
        format!("workspace number {}", d.num)
    } else {
        format!("workspace {}", sway::quote(&d.name))
    }
}

/// How a window gets a workspace of its own between two (`all`: every workspace): the
/// number it takes, and the ones above that have to move up for it, first to last.
fn make_room(all: &[Desk], before: &Desk, after: &Desk) -> Option<(i32, Vec<(String, String)>)> {
    let used = |n: i32| all.iter().any(|d| d.num == n);
    if before.num <= 0 || after.num <= before.num {
        return None;
    }
    if let Some(n) = (before.num + 1..after.num).find(|n| !used(*n)) {
        return Some((n, Vec::new()));
    }
    let end = (after.num..=9).find(|n| !used(*n))?;
    let up = (after.num..end).rev().filter_map(|n| all.iter().find(|d| d.num == n)).map(|d| {
        let rest = d.name.strip_prefix(&d.num.to_string()).unwrap_or("");
        (d.name.clone(), format!("{}{rest}", d.num + 1))
    });
    Some((after.num, up.collect()))
}

/// Whether window `i` of `all` is whole on the screen: visible and with no window
/// above it in the way.
fn uncovered(all: &[sway::Win], i: usize) -> bool {
    let r = |w: &sway::Win| {
        let b = view::body(w);
        (b.0 as f32, b.1 as f32, b.2 as f32, b.3 as f32)
    };
    all[i].visible && !all[i + 1..].iter().any(|o| o.visible && lite_ui::overlaps(r(o), r(&all[i]))) && !all.iter().enumerate().any(|(j, o)| j != i && o.visible && o.fullscreen)
}

/// The session is locked: nothing of the screen is copied.
fn locked() -> bool {
    std::os::unix::net::UnixDatagram::unbound().is_ok_and(|s| s.connect(app::socket_path(bus::LOCK_SCREEN)).is_ok())
}

/// The compositor paints the pointer into the picture of the screen: no copy is
/// without it unless it is hidden first. Everywhere else the pointer is a plane of its
/// own, which a copy leaves out.
fn painted_pointer() -> bool {
    let is = |k: &str, words: &[&str]| std::env::var(k).is_ok_and(|v| words.iter().any(|w| v.contains(w)));
    is("WLR_NO_HARDWARE_CURSORS", &["1"]) || is("WLR_BACKENDS", &["headless", "wayland", "x11"])
}

/// Whether this machine is better off without flights, before one was tried.
fn plain_machine() -> bool {
    match std::env::var("LITE_OVERVIEW").as_deref() {
        Ok("plain") => true,
        Ok("fly") => false,
        _ => std::env::var("WLR_RENDERER").is_ok_and(|r| r == "pixman") || lite_hw::machine().tier == lite_hw::Tier::Minimal,
    }
}

impl Overview {
    fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Waiting(_) | Phase::Open)
    }

    fn open(&mut self, cx: &mut Cx<Self>) {
        if self.is_open() || locked() {
            return;
        }
        if self.phase == Phase::Closing {
            // Turned back halfway.
            self.phase = Phase::Open;
            self.open.to(1.0, FLY, Ease::OutCubic);
            for s in &mut self.screens {
                s.back();
                cx.set_input_region(s.root, None);
                cx.set_keyboard(s.root, if s.main { KeyboardInteractivity::Exclusive } else { KeyboardInteractivity::None });
                cx.mark(s.root);
            }
            return bus::panel_opened(bus::OVERVIEW);
        }
        self.asked = Instant::now();
        if self.again > 0 {
            self.again -= 1;
            if self.again == 0 {
                (self.plain, self.still) = (plain_machine(), false);
            }
        }
        let Some(mut ipc) = self.ipc.take().or_else(Ipc::connect) else {
            eprintln!("lite-overview: sway does not answer");
            return;
        };
        // What happened while nobody looked is known by asking.
        ipc.drain_events();
        self.apps.forget();
        self.keep_at = None;
        let desks = ipc.desks();
        let focused = desks.iter().find(|d| d.focused).map(|d| d.output.clone());
        let outputs = ipc.outputs();
        self.used = desks.iter().map(|d| d.num).collect();
        if !self.plain {
            self.start_live(cx);
        }
        let blur = glass::compositor_blur();
        let settings = lite_core::Settings::load();
        let shade = lite_core::theme::c(if blur && !self.plain { "overview.backdrop" } else { "overview.faded" });
        for (name, rect, scale) in outputs {
            let main = focused.as_deref().is_none_or(|f| f == name);
            // A full-screen window covers the bar too.
            let full = desks.iter().filter(|d| d.output == name && d.visible).flat_map(|d| &d.windows).any(|w| w.fullscreen);
            let top = if full { 0 } else { BAR_H as i32 };
            let mut spec = LayerSpec::overlay(bus::OVERVIEW, top);
            if !main {
                spec.keyboard = KeyboardInteractivity::None;
            }
            let root = cx.create_named(spec, &name);
            let (qh, mgr) = (cx.qh.clone(), cx.alpha_manager().cloned());
            let Some(w) = cx.win(root) else { continue };
            w.ui.enable_opacity(mgr.as_ref(), &qh);
            w.ui.set_opacity(0.0);
            let Some(stage) = Stage::new(&w.ui.wl) else {
                cx.destroy(root);
                continue;
            };
            self.plain |= !stage.moves();
            let plain = self.plain;
            let mut s = Screen::new(Setup { root, name, out: rect, top, scale: scale as f32, stage, plain, main });
            s.more = free_number(&self.used).is_some();
            s.set(&desks, &mut self.apps);
            s.take_off();
            let look = Look { wallpaper: settings.wallpaper, screen: (rect.2 as u32, rect.3 as u32), scale: scale as f32, top: top as u32, blur: blur && !plain, shade };
            self.grounds.push((root, ground::get(look)));
            self.screens.push(s);
        }
        if self.screens.is_empty() {
            self.live = None;
            return;
        }
        if self.can_take == Some(true) {
            // Painting is slow where pictures are kept, and taking a window too: what was
            // seen last is shown at once, and made new after the first frame.
            self.kept.retain(|id| desks.iter().flat_map(|d| &d.windows).any(|w| w.id == id));
            self.hand_out();
            self.live_later = self.plain && self.screens.iter().all(|s| s.listed().iter().all(|&i| s.has(s.tiles[i].win.id)));
        }
        if !self.live_later && self.live.is_none() {
            self.start_live(cx);
        }
        if self.can_take != Some(true) {
            if painted_pointer() {
                (self.to_copy, self.entered, self.nudged) = (Some(desks), false, false);
            } else {
                self.copy_screen(&desks);
            }
        }
        self.ipc = Some(ipc);
        self.open.set(0.0);
        self.frames = (0, None);
        self.painted = false;
        self.wheel = (0.0, None);
        self.phase = Phase::Waiting(self.asked + PATIENCE);
        self.want(false);
        bus::panel_opened(bus::OVERVIEW);
    }

    /// Begins to take single windows, where the compositor can.
    fn start_live(&mut self, cx: &mut Cx<Self>) {
        self.live_later = false;
        if self.can_take != Some(false) {
            self.live = live::Live::new(&cx.shm);
            self.can_take = Some(self.live.is_some());
        }
    }

    /// Asks the compositor for the pictures the screens want now.
    fn want(&mut self, rest: bool) {
        let Some(live) = &mut self.live else { return };
        for s in &self.screens {
            for (id, name, width, crop, follow) in s.wants(rest) {
                live.want(id, name, width, crop, follow);
            }
        }
        let screens = &self.screens;
        live.keep(|id| screens.iter().any(|s| s.index(id).is_some()));
    }

    /// Copies the windows that are whole on the screens now, and hands every tile the
    /// last picture there is of it.
    fn copy_screen(&mut self, desks: &[Desk]) {
        let mut wants = Vec::new();
        for d in desks.iter().filter(|d| d.visible) {
            let s = self.screens.iter().find(|s| s.name == d.output);
            for (_, w) in d.windows.iter().enumerate().filter(|(i, _)| uncovered(&d.windows, *i)) {
                let b = view::body(w);
                let size = match s.and_then(|s| s.index(w.id).map(|i| s.picture_size(i))) {
                    Some(size) => size,
                    // About as large as it will be shown, whoever is beside it then.
                    None => ((b.2 as f32 * 0.6) as u32, (b.3 as f32 * 0.6) as u32),
                };
                let k = (1400.0 / size.0.max(1) as f32).min(1.0);
                wants.push(grab::Want { id: w.id, rect: b, size: ((size.0 as f32 * k) as u32, (size.1 as f32 * k) as u32) });
            }
        }
        if self.copies && !wants.is_empty() && !locked() {
            self.copying = Some(Copying { got: grab::windows(wants), since: Instant::now(), copied: false });
        }
        self.kept.retain(|id| desks.iter().flat_map(|d| &d.windows).any(|w| w.id == id));
        self.hand_out();
    }

    /// Takes in what came from the copy of the screens.
    fn copied(&mut self, cx: &mut Cx<Self>) {
        use std::sync::mpsc::TryRecvError;
        while let Some(c) = &mut self.copying {
            match c.got.try_recv() {
                Ok(grab::Got::Copied) => {
                    if locked() {
                        // It may be the lock screen that was copied.
                        self.copying = None;
                        break;
                    }
                    c.copied = true;
                    let took = c.since.elapsed();
                    app::trace_input(format_args!("copied the screens in {took:?}"));
                    self.copies = took < SLOW;
                    if painted_pointer() {
                        cx.show_pointer(true);
                    }
                }
                Ok(grab::Got::Picture(id, p)) => {
                    for s in self.screens.iter_mut().filter(|s| s.index(id).is_some()) {
                        if let Some(mut shown) = s.stage.picture(p.width(), p.height()) {
                            shown.copy(&p);
                            s.put(id, shown);
                        }
                        if let Some(i) = s.index(id).filter(|_| s.plain && self.phase == Phase::Open) {
                            cx.mark_area(s.root, s.tile_area(i));
                        }
                    }
                    self.kept.put(id, p);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.copying = None,
            }
        }
    }

    /// The kept pictures go to the tiles that have none.
    fn hand_out(&mut self) {
        for s in &mut self.screens {
            for i in 0..s.tiles.len() {
                let id = s.tiles[i].win.id;
                let Some(k) = self.kept.get(id).filter(|_| !s.has(id)) else { continue };
                if let Some(mut p) = s.stage.picture(k.width(), k.height()) {
                    p.copy(k);
                    s.put(id, p);
                    // A newer one goes into the miniature at once.
                    s.tiles[i].thumb_at = None;
                }
            }
        }
    }

    /// Goes: `command` first, so the desktop is ready under the flight back.
    fn close(&mut self, cx: &mut Cx<Self>, command: Option<&str>) {
        if !self.is_open() {
            return;
        }
        let waiting = matches!(self.phase, Phase::Waiting(_));
        let desks = match self.ipc.as_mut() {
            Some(ipc) => {
                if let Some(c) = command {
                    ipc.command(c);
                }
                ipc.desks()
            }
            None => Vec::new(),
        };
        for s in &mut self.screens {
            if !desks.is_empty() {
                s.land(&desks, &mut self.apps);
            }
            // The keyboard goes back at once, and clicks go through.
            cx.set_keyboard(s.root, KeyboardInteractivity::None);
            cx.set_input_region(s.root, Some((0.0, 0.0, 0.0, 0.0)));
            cx.mark(s.root);
        }
        bus::panel_closed(bus::OVERVIEW);
        self.phase = Phase::Closing;
        self.open.to(0.0, if self.still { Duration::ZERO } else if self.plain { FAST } else { LAND }, Ease::OutCubic);
        if waiting {
            self.shut(cx);
        }
    }

    /// Takes everything off the screens and frees it.
    fn shut(&mut self, cx: &mut Cx<Self>) {
        if self.live.is_some() && self.plain {
            for s in &self.screens {
                for t in &s.tiles {
                    if let Some(p) = t.picture() {
                        self.kept.put(t.win.id, p);
                    }
                }
            }
        }
        (self.live, self.to_copy) = (None, None);
        self.grounds.clear();
        for s in self.screens.drain(..) {
            let root = s.root;
            // The sprites go before the surface they are on.
            drop(s);
            cx.destroy(root);
        }
        self.phase = Phase::Shut;
        self.open.set(0.0);
        let (n, first) = self.frames;
        if let Some(t0) = first.filter(|_| n > 0) {
            app::trace_input(format_args!("closed after {:?}", t0.elapsed()));
        }
        // Where no single window can be taken, the desktop's are kept as they change
        // (not where each would have the pointer in it).
        if self.can_take == Some(true) || !self.copies || painted_pointer() {
            self.ipc = None;
        }
    }

    fn mark(&self, cx: &mut Cx<Self>) {
        for s in &self.screens {
            cx.mark(s.root);
        }
    }

    fn command(&mut self, c: &str) {
        if let Some(i) = self.ipc.as_mut() {
            i.command(c);
        }
    }

    /// Reads the workspaces again and moves everything to its new place.
    fn refresh(&mut self, cx: &mut Cx<Self>) {
        let Some(ipc) = self.ipc.as_mut() else { return };
        let desks = ipc.desks();
        if desks.is_empty() {
            return;
        }
        self.used = desks.iter().map(|d| d.num).collect();
        let more = free_number(&self.used).is_some();
        for s in &mut self.screens {
            s.more = more;
            s.set(&desks, &mut self.apps);
        }
        self.want(false);
        self.hand_out();
        self.mark(cx);
    }

    fn go(&mut self, cx: &mut Cx<Self>, id: i64) {
        // A full-screen window on the way would stay above it.
        let full = self.screens.iter().flat_map(|s| &s.tiles).any(|t| t.win.visible && t.win.fullscreen && t.win.id != id && t.win.focused);
        self.close(cx, Some(&format!("{}[con_id={id}] focus", if full { "fullscreen disable; " } else { "" })));
    }

    fn close_window(&mut self, id: i64) {
        self.command(&format!("[con_id={id}] kill"));
    }

    /// Goes to the workspace beside the one screen `s` shows.
    fn step_desk(&mut self, cx: &mut Cx<Self>, s: usize, by: i32) {
        let screen = &self.screens[s];
        let to = screen.current as i32 + by;
        let Some(d) = usize::try_from(to).ok().and_then(|i| screen.desks.get(i)) else { return };
        let c = workspace_command(d);
        self.command(&c);
        self.refresh(cx);
    }

    /// Lets window `id` go at `to`.
    fn send(&mut self, cx: &mut Cx<Self>, s: usize, id: i64, to: Target) {
        let screen = &self.screens[s];
        let to = match to {
            Target::Desk(d) => screen.desks.get(d).map(workspace_command),
            Target::Plus => free_number(&self.used).map(|n| format!("workspace number {n}")),
            Target::Before(i) => {
                let all: Vec<Desk> = self.screens.iter().flat_map(|s| s.desks.iter().cloned()).collect();
                let room = make_room(&all, &screen.desks[i - 1], &screen.desks[i]);
                room.map(|(n, up)| {
                    for (old, new) in up {
                        self.command(&format!("rename workspace {} to {}", sway::quote(&old), sway::quote(&new)));
                    }
                    format!("workspace number {n}")
                })
            }
        };
        if let Some(to) = to {
            self.command(&format!("[con_id={id}] move container to {to}"));
        }
        self.refresh(cx);
    }

    /// The window the keyboard acts on: the chosen one, else the one with the focus.
    fn subject(&self, s: usize) -> Option<i64> {
        let s = &self.screens[s];
        let listed = s.listed();
        s.chosen.filter(|id| listed.iter().any(|&i| s.tiles[i].win.id == *id)).or_else(|| listed.iter().map(|&i| &s.tiles[i].win).find(|w| w.focused).map(|w| w.id))
    }

    /// The pictures and backgrounds that came.
    fn receive(&mut self, cx: &mut Cx<Self>) {
        let late = self.phase == Phase::Open;
        let mut done = Vec::new();
        self.grounds.retain(|(id, rx)| match rx.try_recv() {
            Ok(g) => {
                done.push((*id, g));
                false
            }
            Err(e) => e == std::sync::mpsc::TryRecvError::Empty,
        });
        for (id, g) in done {
            if let Some(s) = self.screens.iter_mut().find(|s| s.root == id) {
                s.ground(g);
                cx.mark(id);
            }
        }
        for s in &mut self.screens {
            s.stage.pump();
        }
        let Some(live) = &mut self.live else { return };
        let Some(stage) = self.screens.first().map(|s| &s.stage) else { return };
        for (id, p) in live.pump(stage) {
            let Some(s) = self.screens.iter_mut().find(|s| s.index(id).is_some()) else { continue };
            if let Some(old) = s.put(id, p) {
                live.give(id, old);
            }
            if s.plain && late {
                if let Some(i) = s.index(id) {
                    cx.mark_area(s.root, s.tile_area(i));
                }
            }
        }
    }

    /// Whether everything an opening shows first is there.
    fn ready(&self, cx: &mut Cx<Self>) -> bool {
        let pictures = self.live.as_ref().is_none_or(|l| self.screens.iter().all(|s| s.listed().iter().map(|&i| s.tiles[i].win.id).all(|id| s.has(id) || !l.waits_for(id))));
        pictures && self.to_copy.is_none() && self.copying.is_none() && self.grounds.is_empty() && self.shown(cx)
    }

    /// Whether the compositor has sized every surface.
    fn shown(&self, cx: &mut Cx<Self>) -> bool {
        self.screens.iter().all(|s| cx.win(s.root).is_some_and(|w| w.configured))
    }

    /// Keeps the pictures of the windows on the desktop, while closed.
    fn keep(&mut self) {
        self.keep_at = None;
        let Some(ipc) = self.ipc.as_mut() else { return };
        let desks = ipc.desks();
        self.copy_screen(&desks);
    }
}

impl App for Overview {
    /// Tab goes from window to window.
    fn own_key(&self, _id: Id, k: &Key) -> bool {
        k.code == keys::code::TAB
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if let Some(s) = self.screens.iter_mut().find(|s| s.root == id) {
            s.resized((w as f32, h as f32), s.scale);
        }
    }

    fn closed(&mut self, cx: &mut Cx<Self>, id: Id) {
        self.screens.retain(|s| s.root != id);
        if self.screens.is_empty() && self.phase != Phase::Shut {
            bus::panel_closed(bus::OVERVIEW);
            self.shut(cx);
        }
    }

    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        let waiting = matches!(self.phase, Phase::Waiting(_));
        // Painted once, with the pictures that came (nothing of it shows before).
        let Some(s) = self.screens.iter_mut().find(|s| s.root == id).filter(|s| !(waiting && s.plain)) else { return };
        let t0 = Instant::now();
        glass::set_origin(Some((0.0, s.top as f32)));
        s.paint(cv, &mut self.text);
        glass::set_origin(None);
        app::trace_input(format_args!("painted in {:?}", t0.elapsed()));
        self.painted = true;
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let Some(n) = self.screens.iter().position(|s| s.root == id).filter(|_| self.is_open()) else { return };
        self.entered |= matches!(ev, Pointer::Enter { .. });
        let s = &mut self.screens[n];
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if let Some(held) = s.drag.as_ref().map(|d| d.id) {
                    let was = s.drag.as_ref().and_then(|d| d.moving.then(|| s.drop_at(d.at.0, d.at.1)).flatten());
                    let old = s.index(held).map(|i| s.tile_area(i));
                    if !s.pull(x, y, SLOP) {
                        return;
                    }
                    let now = s.drop_at(x, y);
                    if s.plain {
                        for r in [old, s.index(held).map(|i| s.tile_area(i))].into_iter().flatten() {
                            cx.mark_area(id, r);
                        }
                    }
                    if was != now {
                        for r in [was, now].into_iter().flatten().map(|t| target_area(s, t)) {
                            cx.mark_area(id, r);
                        }
                    }
                    return;
                }
                let h = s.hit_at(x, y);
                s.fx.hover(h);
                let on = match h {
                    Some(Hit::Tile(i) | Hit::Close(i)) => Some(i),
                    _ => None,
                };
                if on.is_some() || !s.by_key {
                    let old = s.chosen;
                    s.choose(on, false);
                    if s.plain {
                        for h in [old, on].into_iter().flatten().map(Hit::Tile) {
                            cx.mark_area(id, s.rect_of(h));
                        }
                    }
                }
            }
            Pointer::Leave => {
                s.fx.hover(None);
                if !s.by_key && s.drag.is_none() {
                    let old = s.chosen;
                    s.choose(None, false);
                    if let Some(i) = old.filter(|_| s.plain) {
                        cx.mark_area(id, s.rect_of(Hit::Tile(i)));
                    }
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => match s.hit_at(x, y) {
                Some(Hit::Tile(i)) => s.press(i, x, y),
                Some(Hit::Close(i)) => self.close_window(i),
                Some(Hit::Clear) => {
                    s.query.set("");
                    s.searched();
                    self.want(false);
                    cx.mark(id);
                }
                Some(Hit::Search) => {
                    let r = field::search_parts(s.plan.search, !s.query.is_empty()).field;
                    s.query.click(&self.text, r, x, 14.0);
                    cx.mark_area(id, s.plan.search);
                }
                Some(Hit::Desk(i)) => {
                    let c = s.desks.get(i).map(workspace_command);
                    self.close(cx, c.as_deref());
                }
                Some(Hit::Plus) => {
                    if let Some(n) = free_number(&self.used) {
                        self.close(cx, Some(&format!("workspace number {n}")));
                    }
                }
                None => self.close(cx, None),
            },
            Pointer::Press { button: BTN_MIDDLE, x, y } => {
                if let Some(Hit::Tile(i)) = s.hit_at(x, y) {
                    self.close_window(i);
                }
            }
            Pointer::Release { button: BTN_LEFT, x, y } => {
                let Some(d) = s.drag.as_mut() else { return };
                d.at = (x, y);
                let (held, moving) = (d.id, d.moving);
                if !moving {
                    s.drag = None;
                    return self.go(cx, held);
                }
                let to = s.drop_at(x, y);
                s.release(to);
                cx.mark(id);
                if let Some(to) = to {
                    self.send(cx, n, held, to);
                }
            }
            Pointer::Scroll { dy } => {
                let now = Instant::now();
                if self.wheel.1.is_some_and(|t| now < t) || s.searching() {
                    return;
                }
                if self.wheel.0 * dy < 0.0 {
                    self.wheel.0 = 0.0;
                }
                self.wheel.0 += dy;
                // A notch of a wheel is one step, however far it says it scrolled.
                if self.wheel.0.abs() >= WHEEL || dy.abs() >= NOTCH {
                    let by = self.wheel.0.signum() as i32;
                    self.wheel = (0.0, Some(now + WHEEL_REST));
                    self.step_desk(cx, n, by);
                }
            }
            _ => {}
        }
    }

    fn key_repeat(&self) -> bool {
        true
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if !self.is_open() {
            return;
        }
        let Some(n) = self.screens.iter().position(|s| s.main) else { return };
        let from = self.subject(n);
        let s = &mut self.screens[n];
        let id = s.root;
        let listed = s.listed();
        // Ctrl and a number: the chosen window goes to that workspace.
        if let (true, Some(d), Some(w)) = (k.ctrl, k.letter.and_then(|l| l.to_digit(10)).filter(|d| *d > 0), from) {
            self.command(&format!("[con_id={w}] move container to workspace number {d}"));
            return self.refresh(cx);
        }
        let empty = s.query.is_empty();
        let place = from.and_then(|f| listed.iter().position(|&i| s.tiles[i].win.id == f));
        let mut to = None;
        let step = |dx, dy| {
            let rects: Vec<_> = listed.iter().map(|&i| s.at(i)).collect();
            match place.filter(|_| s.chosen.is_some()) {
                Some(p) => plan::step(&rects, p, dx, dy).map(|i| listed[i]),
                // The first arrow shows where the choice begins.
                None => place.map(|p| listed[p]).or(listed.first().copied()),
            }
        };
        match k.code {
            keys::code::ESC if s.drag.is_some() => {
                s.release(None);
                cx.mark(id);
            }
            keys::code::ESC if empty => return self.close(cx, None),
            keys::code::ESC => {
                s.query.set("");
                s.searched();
                self.want(false);
                return cx.mark(id);
            }
            keys::code::ENTER => {
                return match from {
                    Some(i) => self.go(cx, i),
                    None => self.close(cx, None),
                }
            }
            keys::code::TAB if !listed.is_empty() => {
                let len = listed.len();
                let next = place.map_or(0, |p| if k.shift { (p + len - 1) % len } else { (p + 1) % len });
                to = Some(listed[next]);
            }
            keys::code::PAGE_UP | keys::code::PAGE_DOWN => return self.step_desk(cx, n, if k.code == keys::code::PAGE_DOWN { 1 } else { -1 }),
            keys::code::LEFT | keys::code::RIGHT if k.ctrl => return self.step_desk(cx, n, if k.code == keys::code::RIGHT { 1 } else { -1 }),
            keys::code::UP => to = step(0, -1),
            keys::code::DOWN => to = step(0, 1),
            // Left and right move in the text while there is some.
            keys::code::LEFT | keys::code::RIGHT if empty => {
                let by = if k.code == keys::code::RIGHT { 1 } else { -1 };
                to = step(by, 0);
                if to.is_none() {
                    // Past the last window: the next workspace.
                    return self.step_desk(cx, n, by);
                }
            }
            keys::code::DELETE if empty => {
                if let Some(i) = from {
                    return self.close_window(i);
                }
            }
            _ => match s.query.key(k) {
                FieldEvent::Changed => {
                    s.searched();
                    self.want(false);
                    return cx.mark(id);
                }
                FieldEvent::Moved => cx.mark_area(id, s.plan.search),
                _ => {}
            },
        }
        if let Some(i) = to {
            let old = s.chosen.map(Hit::Tile);
            let new = s.tiles[i].win.id;
            s.choose(Some(new), true);
            if s.plain {
                for h in [old, Some(Hit::Tile(new))].into_iter().flatten() {
                    cx.mark_area(id, s.rect_of(h));
                }
            }
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "open" => self.open(cx),
            "close" => self.close(cx, None),
            "toggle" if self.is_open() => self.close(cx, None),
            "toggle" => self.open(cx),
            // The swipe down pulls the overview back, else opens the launcher.
            "down" if self.is_open() => self.close(cx, None),
            "down" => bus::send_or_start(bus::LAUNCHER, "open"),
            _ => {}
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        for s in &mut self.screens {
            s.repaint();
        }
        self.mark(cx);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if self.phase == Phase::Shut {
            self.copied(cx);
            if !self.copies && self.copying.is_none() {
                self.ipc = None;
            }
            if self.keep_at.is_some_and(|t| Instant::now() >= t) {
                self.keep();
            }
            return;
        }
        if self.is_open() && locked() {
            // Nothing is taken or shown any more; it comes back closed.
            bus::panel_closed(bus::OVERVIEW);
            return self.shut(cx);
        }
        if self.to_copy.is_some() && !self.nudged && self.screens.iter().all(|s| cx.win(s.root).is_some_and(|w| w.ui.shown())) {
            // sway tells a new surface of the pointer over it only when that moves.
            self.nudged = true;
            self.command("seat * cursor move 0 0");
        }
        if self.to_copy.is_some() && self.shown(cx) && (self.entered || self.asked.elapsed() > PATIENCE / 2) {
            let desks = self.to_copy.take().unwrap_or_default();
            cx.show_pointer(!self.entered);
            self.copy_screen(&desks);
        }
        self.copied(cx);
        if self.live_later && self.painted && self.phase == Phase::Open && !self.open.running() {
            self.start_live(cx);
            self.want(true);
        }
        self.receive(cx);
        if let Phase::Waiting(until) = self.phase {
            let now = Instant::now();
            // The background is slow only once for a wallpaper: the windows then fly over
            // a dark ground and it comes in under them. What is painted at rest waits a
            // little for it instead.
            let late = now >= until && (self.grounds.is_empty() || !self.plain || now >= self.asked + FIRST);
            // Nothing of the overview may be in the copy.
            let clear = self.to_copy.is_none() && self.copying.as_ref().is_none_or(|c| c.copied);
            if !(self.ready(cx) || (late && clear && self.shown(cx))) {
                return;
            }
            for s in &mut self.screens {
                s.stand_in();
                if s.plain {
                    cx.mark(s.root);
                    continue;
                }
                // The small desktops too, now that there are pictures.
                for i in s.stale() {
                    cx.mark_area(s.root, s.rect_of(Hit::Desk(i)));
                }
            }
            self.phase = Phase::Open;
            self.open.to(1.0, if self.still { Duration::ZERO } else if self.plain { NORMAL } else { FLY }, Ease::OutCubic);
            app::trace_input(format_args!("opens after {:?}, {} windows, {} pictured", self.asked.elapsed(), self.screens.iter().map(|s| s.tiles.len()).sum::<usize>(), self.screens.iter().map(Screen::pictured).sum::<usize>()));
        }
        let v = self.open.value();
        let flying = self.open.running();
        if self.phase == Phase::Closing && !flying && v <= 0.0 {
            return self.shut(cx);
        }
        let qh = cx.qh.clone();
        let mut framed = false;
        for s in &mut self.screens {
            let hovers = s.fx.running();
            s.open = v;
            s.settle();
            for h in hovers.iter().filter(|h| !matches!(h, Hit::Tile(_)) && (s.plain || !matches!(h, Hit::Close(_)))) {
                cx.mark_area(s.root, s.rect_of(*h));
            }
            if v >= 1.0 {
                for i in s.stale() {
                    cx.mark_area(s.root, s.rect_of(Hit::Desk(i)));
                }
            }
            if s.plain && s.drag.as_ref().is_some_and(|d| d.moving) {
                let held = s.drag.as_ref().map(|d| d.id).and_then(|id| s.index(id));
                if let Some(i) = held.filter(|_| s.moving()) {
                    cx.mark_area(s.root, s.tile_area(i));
                }
            }
            let Some(w) = cx.win(s.root).filter(|w| w.configured && !w.ui.frame_pending()) else { continue };
            if w.ui.scale() != s.scale {
                // sway said another scale than the compositor asks for here.
                s.resized(s.size, w.ui.scale());
                w.ui.invalidate_all();
            }
            let veil = if s.plain { v } else { s.veil() };
            let changed = w.ui.set_opacity(veil) | s.compose(&mut self.text);
            // A frame that also repaints takes everything with it.
            framed = true;
            if (changed || flying || s.moving()) && w.ui.shown() && !w.ui.dirty() {
                w.ui.commit_frame(&qh);
            }
        }
        if framed {
            self.pace(flying);
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.phase != Phase::Shut && !matches!(self.phase, Phase::Waiting(_)) && self.screens.iter().any(|s| s.root == id && (self.open.running() || s.moving()))
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let left = |t: Instant| t.saturating_duration_since(now);
        match self.phase {
            Phase::Shut if self.copying.is_some() => Some(Duration::from_millis(4)),
            Phase::Shut => self.keep_at.map(left),
            Phase::Waiting(until) => {
                let soon = if self.grounds.is_empty() && self.to_copy.is_none() && self.copying.is_none() { left(until) } else { Duration::from_millis(4) };
                let next = self.live.as_ref().and_then(|l| l.next()).unwrap_or(soon);
                Some(soon.min(next).max(Duration::from_millis(2)))
            }
            _ => {
                let ground = (!self.grounds.is_empty()).then_some(Duration::from_millis(16));
                let next = if self.copying.is_some() { Some(Duration::from_millis(4)) } else { self.live.as_ref().and_then(|l| l.next()) };
                // Closing with nothing left to move ends at the next turn.
                let end = (self.phase == Phase::Closing).then_some(Duration::from_millis(16));
                let later = self.live_later.then_some(Duration::from_millis(4));
                [ground, next, end, later].into_iter().flatten().min()
            }
        }
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.ipc.iter().map(|i| i.events.as_fd()).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        let Some(i) = self.ipc.as_mut() else { return };
        let (any, alive) = i.drain_events();
        if !alive {
            self.ipc = None;
        } else if any && self.phase == Phase::Shut {
            self.keep_at = Some(Instant::now() + STILL);
        } else if any && self.is_open() {
            // A window closed, opened, moved or took another title.
            self.refresh(cx);
        }
    }
}

/// What is painted anew when a window is held over `t`.
fn target_area(s: &Screen, t: Target) -> lite_ui::R {
    match t {
        Target::Desk(i) => s.rect_of(Hit::Desk(i)),
        Target::Plus => s.rect_of(Hit::Plus),
        Target::Before(i) => lite_ui::geom::union(s.rect_of(Hit::Desk(i - 1)), s.rect_of(Hit::Desk(i))),
    }
}

impl Overview {
    /// Follows the frames of the first flight: on a machine where they come too slowly
    /// the next opening has none.
    fn pace(&mut self, flying: bool) {
        let now = Instant::now();
        match self.frames {
            (_, None) if flying => {
                app::trace_input(format_args!("first frame after {:?}", self.asked.elapsed()));
                self.frames = (1, Some(now));
            }
            // Without motion it is at rest from the start.
            (_, None) if self.phase == Phase::Open => {
                app::trace_input(format_args!("there after {:?}", self.asked.elapsed()));
                self.frames = (u32::MAX, Some(now));
                self.want(true);
            }
            (n, Some(t0)) if n < u32::MAX && self.phase == Phase::Open => {
                if flying {
                    self.frames.0 = n + 1;
                    return;
                }
                let mean = (now - t0) / n.max(1);
                app::trace_input(format_args!("flight of {n} frames, {mean:?} each"));
                if std::env::var_os("LITE_OVERVIEW").is_none() {
                    // More than once in a row, and not a flight that a stall cut to a
                    // frame or two: a laptop that is hot for a moment says nothing of
                    // its compositor.
                    let (slow, times) = if self.plain { (mean > FADE, 2) } else { (mean > SMOOTH && n >= 3, 3) };
                    self.slow = if slow { self.slow + 1 } else { 0 };
                    if self.slow >= times {
                        self.slow = 0;
                        (self.plain, self.still) = (true, self.plain);
                        self.again = AGAIN;
                    }
                }
                self.frames = (u32::MAX, Some(t0));
                // At rest: the workspaces beside this one get their pictures.
                self.want(true);
            }
            _ => {}
        }
    }
}

fn main() {
    lite_core::theme::init();
    i18n::load(bus::OVERVIEW, include_str!("../i18n/en.json"));
    if std::env::args().nth(1).as_deref() == Some("down") {
        if !bus::send(bus::OVERVIEW, "down") {
            bus::send_or_start(bus::LAUNCHER, "open");
        }
        return;
    }
    // Alt+Tab: the next window at once, with no panel.
    if let Some(dir) = std::env::args().nth(1).filter(|a| a == "next" || a == "prev") {
        return sway::cycle_focus(dir == "prev");
    }
    let start_open = bus::panel_command_line(bus::OVERVIEW);
    app::run(bus::OVERVIEW, |cx: &mut Cx<Overview>| {
        let plain = plain_machine();
        let mut o = Overview {
            text: Text::new(),
            apps: Apps::default(),
            screens: Vec::new(),
            phase: Phase::Shut,
            open: Anim::new(0.0),
            ipc: None,
            live: None,
            can_take: None,
            live_later: false,
            kept: grab::Kept::new(if plain { 6 << 20 } else { 24 << 20 }),
            copies: true,
            to_copy: None,
            entered: false,
            nudged: false,
            copying: None,
            keep_at: None,
            grounds: Vec::new(),
            plain,
            still: false,
            painted: false,
            slow: 0,
            again: 0,
            asked: Instant::now(),
            frames: (0, None),
            wheel: (0.0, None),
            used: Vec::new(),
        };
        if start_open {
            o.open(cx);
        }
        o
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_core::sway::Win;

    fn win(id: i64, x: i32, y: i32, visible: bool) -> Win {
        Win { id, app_id: "a".into(), title: "t".into(), rect: (x, y, 100, 100), focused: false, visible, fullscreen: false, floating: true, handle: String::new() }
    }

    fn desk(num: i32) -> Desk {
        Desk { num, name: num.to_string(), output: String::new(), focused: false, visible: false, windows: Vec::new() }
    }

    #[test]
    fn only_whole_windows_are_copied() {
        let all = [win(1, 0, 0, true), win(2, 200, 0, true), win(3, 50, 50, true), win(4, 500, 0, false)];
        assert_eq!((0..4).map(|i| uncovered(&all, i)).collect::<Vec<_>>(), [false, true, true, false]);
        let mut full = [win(1, 0, 0, true), win(2, 200, 0, true)];
        full[0].fullscreen = true;
        assert!(uncovered(&full, 0) && !uncovered(&full, 1));
    }

    #[test]
    fn new_workspaces_take_the_lowest_free_number() {
        assert_eq!(free_number(&[1, 3]), Some(2));
        assert_eq!(free_number(&(1..=9).collect::<Vec<_>>()), None);
        assert_eq!(workspace_command(&desk(4)), "workspace number 4");
        assert_eq!(workspace_command(&Desk { name: "a\"b".into(), ..desk(-1) }), "workspace \"a\\\"b\"");
    }

    #[test]
    fn between_two_the_ones_above_move_up() {
        // A number is free between them.
        let all = [desk(1), desk(3)];
        assert_eq!(make_room(&all, &all[0], &all[1]), Some((2, vec![])));
        // None is: 2 and 3 move up to the gap at 4, the last first.
        let all = [desk(1), desk(2), Desk { name: "3: mail".into(), ..desk(3) }, desk(5)];
        let up = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(make_room(&all, &all[0], &all[1]), Some((2, vec![up("3: mail", "4: mail"), up("2", "3")])));
        let full: Vec<Desk> = (1..=9).map(desk).collect();
        assert_eq!(make_room(&full, &full[0], &full[1]), None);
    }
}
