//! The compositor: one thread, one screen, the newest window on all of it.

use std::fs::File;
use std::io::{PipeReader, PipeWriter, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use lite_ui::typing::Layout;
use rustix::event::{poll, PollFd, PollFlags};
use wayland_protocols::wp::fractional_scale::v1::server::{wp_fractional_scale_manager_v1 as fsm, wp_fractional_scale_v1::WpFractionalScaleV1};
use wayland_protocols::wp::text_input::zv3::server::{zwp_text_input_manager_v3 as tim, zwp_text_input_v3 as ti};
use wayland_protocols::wp::viewporter::server::{wp_viewport::WpViewport, wp_viewporter as vpr};
use wayland_protocols::xdg::shell::server::{xdg_popup::XdgPopup, xdg_positioner::XdgPositioner, xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols_wlr::data_control::v1::server::{
    zwlr_data_control_device_v1 as dcd, zwlr_data_control_manager_v1 as dcm, zwlr_data_control_offer_v1 as dco, zwlr_data_control_source_v1 as dcs,
};
use wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use wayland_server::protocol::{
    wl_buffer::{self, WlBuffer}, wl_callback::WlCallback, wl_compositor, wl_keyboard::{self, WlKeyboard}, wl_output, wl_pointer::WlPointer, wl_region::WlRegion,
    wl_seat, wl_shm, wl_shm_pool, wl_surface::{self, WlSurface}, wl_touch::WlTouch,
};
use wayland_server::{Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New, Resource};

use crate::{Do, News, Screen, ANSWER, MEANT};

const MIMES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
/// The longest text copied out of an app.
const MOST: u64 = 8 << 20;

/// The socket apps come to. One left by a process that ended is replaced.
pub(crate) fn door(path: &Path) -> std::io::Result<UnixListener> {
    let _ = std::fs::remove_file(path);
    let l = UnixListener::bind(path)?;
    l.set_nonblocking(true)?;
    Ok(l)
}

// ---------- what the objects hold ----------

/// Shared memory of an app; it may grow.
struct Pool(Mutex<(File, memmap2::Mmap)>);

struct Buffer {
    pool: Arc<Pool>,
    at: usize,
    w: u32,
    h: u32,
    stride: usize,
}

type Part = (u32, u32, u32, u32);

#[derive(Default)]
struct Surf {
    /// What the next commit brings: a buffer (or none), what changed, who waits for it.
    next: Option<Option<WlBuffer>>,
    parts: Vec<(i32, i32, i32, i32)>,
    asks: Vec<WlCallback>,
    now: Option<WlBuffer>,
    /// Changed and not on the screen yet.
    stale: Option<Part>,
    waits: Vec<WlCallback>,
}

#[derive(Default)]
struct SurfData(Mutex<Surf>);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn join(a: Option<Part>, b: Part) -> Part {
    let Some(a) = a else { return b };
    let (x, y) = (a.0.min(b.0), a.1.min(b.1));
    (x, y, (a.0 + a.2).max(b.0 + b.2) - x, (a.1 + a.3).max(b.1 + b.3) - y)
}

/// A window of the app.
struct Top {
    surface: WlSurface,
    xdg: xdg_surface::XdgSurface,
    top: xdg_toplevel::XdgToplevel,
    /// The size it was last told, in points.
    told: Option<(u32, u32)>,
    shown: bool,
}

struct Guest;
impl ClientData for Guest {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}

struct Comp {
    screen: Box<dyn Screen>,
    news: Box<dyn FnMut(News) + Send>,
    start: Instant,
    serial: u32,
    /// Pixels, points, the scale in 120ths, and the time of a picture.
    px: (u32, u32),
    pt: (u32, u32),
    n: u32,
    frame: Duration,
    seen: bool,
    tops: Vec<Top>,
    scales: Vec<(WpFractionalScaleV1, WlSurface)>,
    touches: Vec<WlTouch>,
    keyboards: Vec<WlKeyboard>,
    /// The surface with the keyboard.
    focus: Option<WlSurface>,
    /// The surface the fingers are on.
    finger: Option<WlSurface>,
    down: Vec<i32>,
    edges: Option<(u32, u32)>,
    last_tick: Instant,
    /// Back was asked for: until when the app has to answer it.
    back: Option<Instant>,
    layout: Layout,
    fields: Vec<ti::ZwpTextInputV3>,
    /// The field being written in, as the app said last: (x, y, w, h), and what comes
    /// with the next commit.
    field: Option<(i32, i32, i32, i32)>,
    field_next: Option<(i32, i32, i32, i32)>,
    writing: bool,
    /// The last tap: when, and where in points.
    tap: Option<(Instant, f32, f32)>,
    tapping: Option<(f32, f32)>,
    devices: Vec<dcd::ZwlrDataControlDeviceV1>,
    source: Option<dcs::ZwlrDataControlSourceV1>,
    clip: bool,
    pastes: Vec<OwnedFd>,
    /// Where a copied text goes once it is read, and what wakes the loop for it.
    copied: std::sync::mpsc::Sender<String>,
    bell: Arc<PipeWriter>,
}

pub(crate) fn run(door: UnixListener, from: Receiver<Do>, mut wake: PipeReader, bell: Arc<PipeWriter>, screen: Box<dyn Screen>, news: Box<dyn FnMut(News) + Send>) {
    let mut display: Display<Comp> = Display::new().expect("a display");
    let mut dh = display.handle();
    dh.create_global::<Comp, wl_compositor::WlCompositor, ()>(6, ());
    dh.create_global::<Comp, wl_shm::WlShm, ()>(1, ());
    dh.create_global::<Comp, xdg_wm_base::XdgWmBase, ()>(5, ());
    dh.create_global::<Comp, wl_seat::WlSeat, ()>(7, ());
    dh.create_global::<Comp, wl_output::WlOutput, ()>(4, ());
    dh.create_global::<Comp, fsm::WpFractionalScaleManagerV1, ()>(1, ());
    dh.create_global::<Comp, vpr::WpViewporter, ()>(1, ());
    dh.create_global::<Comp, tim::ZwpTextInputManagerV3, ()>(1, ());
    dh.create_global::<Comp, dcm::ZwlrDataControlManagerV1, ()>(2, ());
    let (copied, copies) = std::sync::mpsc::channel();
    let mut c = Comp {
        screen, news, start: Instant::now(), serial: 0, px: (0, 0), pt: (0, 0), n: 120, frame: Duration::from_micros(16_667), seen: true,
        tops: Vec::new(), scales: Vec::new(), touches: Vec::new(), keyboards: Vec::new(), focus: None, finger: None, down: Vec::new(), edges: None, last_tick: Instant::now(), back: None,
        layout: Layout::new("àèéìòù€äöüßñç"), fields: Vec::new(), field: None, field_next: None, writing: false, tap: None, tapping: None,
        devices: Vec::new(), source: None, clip: false, pastes: Vec::new(), copied, bell,
    };
    let mut guests: Vec<Client> = Vec::new();
    loop {
        loop {
            match from.try_recv() {
                Ok(what) => c.act(&dh, what),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        while let Ok(t) = copies.try_recv() {
            (c.news)(News::Copied(t));
        }
        let wait = [c.tick(), c.answer()].into_iter().flatten().min();
        if display.flush_clients().is_err() {
            return;
        }
        let ready = {
            let ms = wait.map_or(-1, |d| d.as_micros().div_ceil(1000) as i32);
            let display_fd = display.as_fd();
            let mut fds = [PollFd::new(&display_fd, PollFlags::IN), PollFd::new(&door, PollFlags::IN), PollFd::new(&wake, PollFlags::IN)];
            if poll(&mut fds, ms).is_err() {
                continue;
            }
            fds.map(|f| !f.revents().is_empty())
        };
        if ready[2] {
            let mut b = [0u8; 256];
            while wake.read(&mut b).is_ok_and(|n| n == b.len()) {}
        }
        if ready[1] {
            while let Ok((s, _)) = door.accept() {
                if let Some(g) = welcome(&mut dh, s) {
                    guests.push(g);
                }
            }
        }
        if ready[0] {
            let had = c.tops.len();
            if display.dispatch_clients(&mut c).is_err() {
                return;
            }
            c.tops.retain(|t| t.surface.is_alive() && t.top.is_alive());
            if had > 0 && c.tops.is_empty() {
                c.field = None;
                c.write(false);
                (c.news)(News::Gone);
            } else if had > c.tops.len() {
                // The window under the one that closed.
                c.refocus();
                c.repaint();
            }
        }
    }
}

fn welcome(dh: &mut DisplayHandle, s: UnixStream) -> Option<Client> {
    dh.insert_client(s, Arc::new(Guest)).ok()
}

impl Comp {
    fn now(&self) -> u32 {
        self.start.elapsed().as_millis() as u32
    }

    fn serial(&mut self) -> u32 {
        self.serial += 1;
        self.serial
    }

    fn points(&self, x: f32, y: f32) -> (f64, f64) {
        let k = 120.0 / self.n as f64;
        (x as f64 * k, y as f64 * k)
    }

    fn act(&mut self, dh: &DisplayHandle, what: Do) {
        let time = self.now();
        match what {
            Do::Size { w, h, scale, hz } => {
                if w == 0 || h == 0 {
                    return;
                }
                self.px = (w, h);
                let old = self.n;
                let (pw, ph, n) = crate::fit(w, h, scale);
                (self.pt, self.n) = ((pw, ph), n);
                self.frame = Duration::from_secs_f32(1.0 / hz.clamp(24.0, 240.0));
                if n != old {
                    self.scales.retain(|(s, _)| s.is_alive());
                    for (s, _) in &self.scales {
                        s.preferred_scale(n);
                    }
                }
                self.configure();
            }
            Do::Down { id, x, y } => {
                let Some(on) = self.tops.last().map(|t| t.surface.clone()) else { return };
                let (x, y) = self.points(x, y);
                if self.down.is_empty() {
                    self.finger = Some(on);
                    self.tapping = Some((x as f32, y as f32));
                } else {
                    self.tapping = None;
                }
                self.down.push(id);
                let serial = self.serial();
                let Some(on) = self.finger.clone().filter(Resource::is_alive) else { return };
                self.touch(&on, |t| t.down(serial, time, &on, id, x, y));
            }
            Do::Move { id, x, y } if self.down.contains(&id) => {
                let (x, y) = self.points(x, y);
                if self.tapping.is_some_and(|(a, b)| (a - x as f32).hypot(b - y as f32) > 12.0) {
                    self.tapping = None;
                }
                if let Some(on) = self.finger.clone() {
                    self.touch(&on, |t| t.motion(time, id, x, y));
                }
            }
            Do::Up { id } if self.down.contains(&id) => {
                self.down.retain(|d| *d != id);
                let serial = self.serial();
                if let Some(on) = self.finger.clone() {
                    self.touch(&on, |t| t.up(serial, time, id));
                }
                if let Some((x, y)) = self.tapping.take() {
                    self.tap = Some((Instant::now(), x, y));
                    let on = |f: (i32, i32, i32, i32)| x >= f.0 as f32 && y >= f.1 as f32 && x <= (f.0 + f.2) as f32 && y <= (f.1 + f.3) as f32;
                    if self.field.is_some_and(on) {
                        self.write(true);
                    }
                }
            }
            Do::Cancel => {
                self.down.clear();
                self.tapping = None;
                if let Some(on) = self.finger.take() {
                    self.touch(&on, WlTouch::cancel);
                }
            }
            Do::Text(t) => self.text(&t),
            Do::Key { code, ctrl, shift } => {
                self.mods(shift as u32 | (ctrl as u32) << 2);
                self.press(code);
                self.mods(0);
            }
            Do::Clip(on) => {
                self.clip = on;
                // What the app copied is what the phone has: the app keeps its own.
                self.source = None;
                self.offer(dh);
            }
            Do::Paste(t) => {
                for fd in std::mem::take(&mut self.pastes) {
                    let t = t.clone();
                    // One that does not read must not hold the window.
                    std::thread::spawn(move || File::from(fd).write_all(t.as_bytes()));
                }
            }
            Do::Seen(on) => {
                self.seen = on;
                if on {
                    self.repaint();
                }
            }
            Do::Repaint => self.repaint(),
            Do::Back => {
                self.press(lite_ui::keys::code::ESC);
                self.back = Some(Instant::now() + ANSWER);
            }
            Do::Close => self.close(),
            Do::Move { .. } | Do::Up { .. } => {}
        }
    }

    fn close(&self) {
        if let Some(t) = self.tops.last() {
            t.top.close();
        }
    }

    /// Closes the window when the back gesture changed nothing in it. How long it still has.
    fn answer(&mut self) -> Option<Duration> {
        let left = self.back?.checked_duration_since(Instant::now());
        if left.is_none() {
            self.back = None;
            self.close();
        }
        left
    }

    // ---------- pictures ----------

    /// Shows what changed and lets the app draw the next picture, once a frame. How long
    /// until there is something to do; `None`: until somebody says something.
    fn tick(&mut self) -> Option<Duration> {
        if !self.seen {
            return None;
        }
        let busy = self.tops.last().is_some_and(|t| t.surface.data::<SurfData>().is_some_and(|d| !lock(&d.0).waits.is_empty()));
        if !busy {
            return None;
        }
        let gone = self.last_tick.elapsed();
        if gone < self.frame {
            return Some(self.frame - gone);
        }
        // Paced by the clock, not by when this ran: a late turn does not slow the rest.
        self.last_tick = if gone < 2 * self.frame { self.last_tick + self.frame } else { Instant::now() };
        let time = self.now();
        for t in &self.tops {
            if let Some(d) = t.surface.data::<SurfData>() {
                for w in std::mem::take(&mut lock(&d.0).waits) {
                    w.done(time);
                }
            }
        }
        None
    }

    fn repaint(&mut self) {
        let Some(t) = self.tops.last() else { return };
        if let Some(d) = t.surface.data::<SurfData>() {
            let mut s = lock(&d.0);
            if let Some((w, h)) = s.now.as_ref().and_then(|b| b.data::<Buffer>()).map(|b| (b.w, b.h)) {
                s.stale = Some((0, 0, w, h));
            }
        }
        self.show(self.tops.len() - 1);
    }

    /// Puts window `i` on the screen where it changed. Only the newest is there.
    fn show(&mut self, i: usize) {
        if !self.seen || i + 1 != self.tops.len() {
            return;
        }
        let Some(d) = self.tops[i].surface.data::<SurfData>() else { return };
        let mut s = lock(&d.0);
        let (Some(part), Some(b)) = (s.stale, s.now.as_ref().and_then(|b| b.data::<Buffer>())) else { return };
        let (mut done, mut edges) = (false, None);
        {
            let m = lock(&b.pool.0);
            if let Some(px) = m.1.get(b.at..b.at + b.stride * b.h as usize) {
                done = self.screen.show(px, b.stride, b.w, b.h, part);
                // By the side, where the words of a list do not pass.
                let at = |y: u32| px.get(y as usize * b.stride..).map_or(0, |p| u32::from_be_bytes([0, p[0], p[1], p[2]]));
                edges = Some((at(0), at(b.h - 1)));
            }
        }
        if done {
            s.stale = None;
        }
        drop(s);
        if done && self.edges != edges {
            self.edges = edges;
            let (top, foot) = edges.unwrap_or_default();
            (self.news)(News::Edges(top, foot));
        }
        if done && !std::mem::replace(&mut self.tops[i].shown, true) {
            (self.news)(News::Shown);
        }
    }

    fn commit(&mut self, surface: &WlSurface, d: &SurfData) {
        let mut s = lock(&d.0);
        let asks = std::mem::take(&mut s.asks);
        s.waits.extend(asks);
        let parts = std::mem::take(&mut s.parts);
        if let Some(b) = s.next.take() {
            self.back = None;
            // Kept until the next one, to show it again on a new screen.
            if let Some(old) = std::mem::replace(&mut s.now, b).filter(|o| o.is_alive() && s.now.as_ref() != Some(o)) {
                old.release();
            }
        }
        match s.now.as_ref().and_then(|b| b.data::<Buffer>()).map(|b| (b.w as i32, b.h as i32)) {
            Some((w, h)) => {
                for (x, y, pw, ph) in parts {
                    let (a, b) = (x.clamp(0, w), y.clamp(0, h));
                    let (c, d) = (x.saturating_add(pw).clamp(a, w), y.saturating_add(ph).clamp(b, h));
                    if c > a && d > b {
                        s.stale = Some(join(s.stale, (a as u32, b as u32, (c - a) as u32, (d - b) as u32)));
                    }
                }
            }
            None => s.stale = None,
        }
        drop(s);
        let Some(i) = self.tops.iter().position(|t| &t.surface == surface) else { return };
        if self.tops[i].told.is_none() {
            self.configure();
        } else {
            self.show(i);
        }
    }

    /// Tells the windows the size of the screen.
    fn configure(&mut self) {
        if self.pt == (0, 0) {
            return;
        }
        let (w, h) = self.pt;
        for i in 0..self.tops.len() {
            if self.tops[i].told == Some((w, h)) {
                continue;
            }
            let serial = self.serial();
            let first = self.tops[i].told.replace((w, h)).is_none();
            let t = &self.tops[i];
            t.top.configure(w as i32, h as i32, (xdg_toplevel::State::Fullscreen as u32).to_ne_bytes().into_iter().chain((xdg_toplevel::State::Activated as u32).to_ne_bytes()).collect());
            t.xdg.configure(serial);
            if first {
                self.refocus();
            }
        }
    }

    // ---------- input ----------

    fn touch(&mut self, on: &WlSurface, say: impl Fn(&WlTouch)) {
        self.touches.retain(Resource::is_alive);
        for t in self.touches.iter().filter(|t| t.client().map(|c| c.id()) == on.client().map(|c| c.id())) {
            say(t);
            t.frame();
        }
    }

    /// Gives the keyboard to the newest window.
    fn refocus(&mut self) {
        let to = self.tops.last().map(|t| t.surface.clone());
        if to == self.focus {
            return;
        }
        let old = std::mem::replace(&mut self.focus, to);
        let serial = self.serial();
        self.keyboards.retain(Resource::is_alive);
        self.fields.retain(Resource::is_alive);
        if let Some(s) = old.filter(Resource::is_alive) {
            self.keyboards.iter().filter(|k| same(*k, &s)).for_each(|k| k.leave(serial, &s));
            self.fields.iter().filter(|k| same(*k, &s)).for_each(|k| k.leave(&s));
            self.field = None;
        }
        if let Some(s) = self.focus.clone() {
            self.keyboards.iter().filter(|k| same(*k, &s)).for_each(|k| k.enter(serial, &s, Vec::new()));
            self.fields.iter().filter(|k| same(*k, &s)).for_each(|k| k.enter(&s));
        }
    }

    fn keys(&mut self) -> Vec<WlKeyboard> {
        self.keyboards.retain(Resource::is_alive);
        let Some(on) = &self.focus else { return Vec::new() };
        self.keyboards.iter().filter(|k| same(*k, on)).cloned().collect()
    }

    fn mods(&mut self, held: u32) {
        let serial = self.serial();
        for k in self.keys() {
            k.modifiers(serial, held, 0, 0, 0);
        }
    }

    fn press(&mut self, key: u32) {
        let time = self.now();
        for state in [wl_keyboard::KeyState::Pressed, wl_keyboard::KeyState::Released] {
            let serial = self.serial();
            for k in self.keys() {
                k.key(serial, time, key, state);
            }
        }
    }

    fn text(&mut self, t: &str) {
        if t.chars().any(|c| self.layout.key(c).is_none()) {
            if !t.chars().fold(true, |ok, c| self.layout.add(c) && ok) {
                self.layout = Layout::new(t);
            }
            for k in self.keys() {
                self.keymap(&k);
            }
        }
        let mut held = false;
        for c in t.chars() {
            let Some((key, shift)) = self.layout.key(c) else { continue };
            if shift != held {
                self.mods(shift as u32);
                held = shift;
            }
            self.press(key);
        }
        if held {
            self.mods(0);
        }
    }

    fn keymap(&self, k: &WlKeyboard) {
        let mut text = self.layout.xkb().into_bytes();
        text.push(0);
        let Ok(fd) = rustix::fs::memfd_create("lite-keymap", rustix::fs::MemfdFlags::CLOEXEC) else { return };
        let mut f = File::from(fd);
        if f.write_all(&text).is_ok() {
            k.keymap(wl_keyboard::KeymapFormat::XkbV1, f.as_fd(), text.len() as u32);
        }
    }

    /// The app's text field with the focus changed: a tap that brought it wants to write.
    /// One that has the focus when the app opens does not bring the keyboard by itself.
    fn fielded(&mut self) {
        let old = std::mem::replace(&mut self.field, self.field_next);
        match self.field {
            None => self.write(false),
            Some((x, y, w, h)) => {
                let tap = self.tap.filter(|t| t.0.elapsed() < MEANT);
                let on = tap.is_some_and(|(_, a, b)| a >= x as f32 && b >= y as f32 && a <= (x + w) as f32 && b <= (y + h) as f32);
                if on || (tap.is_some() && old.is_none()) {
                    self.write(true);
                }
            }
        }
    }

    fn write(&mut self, on: bool) {
        // Said again when it is wanted: the person may have put the keyboard away.
        if on || self.writing {
            self.writing = on;
            self.tap = None;
            (self.news)(News::Write(on));
        }
    }

    // ---------- the clipboard ----------

    /// Offers every device what the phone's clipboard has.
    fn offer(&mut self, dh: &DisplayHandle) {
        self.devices.retain(Resource::is_alive);
        for d in self.devices.clone() {
            self.offer_to(dh, &d);
        }
    }

    fn offer_to(&self, dh: &DisplayHandle, d: &dcd::ZwlrDataControlDeviceV1) {
        if !self.clip {
            return d.selection(None);
        }
        let Some(c) = d.client() else { return };
        let Ok(o) = c.create_resource::<dco::ZwlrDataControlOfferV1, (), Comp>(dh, d.version(), ()) else { return };
        d.data_offer(&o);
        for m in MIMES {
            o.offer(m.into());
        }
        d.selection(Some(&o));
    }
}

fn same(a: &impl Resource, b: &WlSurface) -> bool {
    a.client().is_some_and(|a| b.client().is_some_and(|b| a.id() == b.id()))
}

// ---------- the protocol ----------

macro_rules! global {
    ($($t:ty),*) => {$(
        impl GlobalDispatch<$t, ()> for Comp {
            fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, r: New<$t>, _: &(), init: &mut DataInit<'_, Self>) {
                init.init(r, ());
            }
        }
    )*};
}
global!(wl_compositor::WlCompositor, xdg_wm_base::XdgWmBase, fsm::WpFractionalScaleManagerV1, vpr::WpViewporter, tim::ZwpTextInputManagerV3, dcm::ZwlrDataControlManagerV1);

macro_rules! quiet {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for Comp {
            fn request(_: &mut Self, _: &Client, _: &$t, _: <$t as Resource>::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
        }
    )*};
}
quiet!(WlRegion, WlCallback, wl_output::WlOutput, WpFractionalScaleV1, WpViewport, WlTouch, WlKeyboard, WlPointer, XdgPositioner, XdgPopup, xdg_toplevel::XdgToplevel);

impl Dispatch<wl_compositor::WlCompositor, ()> for Comp {
    fn request(_: &mut Self, _: &Client, _: &wl_compositor::WlCompositor, r: wl_compositor::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match r {
            wl_compositor::Request::CreateSurface { id } => {
                init.init(id, SurfData::default());
            }
            wl_compositor::Request::CreateRegion { id } => {
                init.init(id, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<WlSurface, SurfData> for Comp {
    fn request(c: &mut Self, _: &Client, s: &WlSurface, r: wl_surface::Request, d: &SurfData, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match r {
            wl_surface::Request::Attach { buffer, .. } => lock(&d.0).next = Some(buffer),
            // lite-ui says it in pixels of the buffer; one that says it in points means more.
            wl_surface::Request::Damage { .. } => lock(&d.0).parts.push((0, 0, i32::MAX, i32::MAX)),
            wl_surface::Request::DamageBuffer { x, y, width, height } => lock(&d.0).parts.push((x, y, width, height)),
            wl_surface::Request::Frame { callback } => {
                let cb = init.init(callback, ());
                lock(&d.0).asks.push(cb);
            }
            wl_surface::Request::Commit => c.commit(s, d),
            _ => {}
        }
    }

    fn destroyed(c: &mut Self, _: ClientId, s: &WlSurface, _: &SurfData) {
        c.tops.retain(|t| &t.surface != s);
        c.scales.retain(|x| &x.1 != s);
        if c.finger.as_ref() == Some(s) {
            c.finger = None;
        }
    }
}

impl GlobalDispatch<wl_shm::WlShm, ()> for Comp {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, r: New<wl_shm::WlShm>, _: &(), init: &mut DataInit<'_, Self>) {
        // The first is what lite-ui draws in, and what Android shows: rows are copied as
        // they are. The other two every compositor must have.
        let s = init.init(r, ());
        for f in [wl_shm::Format::Abgr8888, wl_shm::Format::Argb8888, wl_shm::Format::Xrgb8888] {
            s.format(f);
        }
    }
}

impl Dispatch<wl_shm::WlShm, ()> for Comp {
    fn request(_: &mut Self, _: &Client, shm: &wl_shm::WlShm, r: wl_shm::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        if let wl_shm::Request::CreatePool { id, fd, size } = r {
            let f = File::from(fd);
            // SAFETY: the memory is an app's of ours, which only grows it.
            match unsafe { memmap2::MmapOptions::new().len(size.max(1) as usize).map(&f) } {
                Ok(m) => {
                    init.init(id, Arc::new(Pool(Mutex::new((f, m)))));
                }
                Err(e) => shm.post_error(wl_shm::Error::InvalidFd, e.to_string()),
            }
        }
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, Arc<Pool>> for Comp {
    fn request(_: &mut Self, _: &Client, p: &wl_shm_pool::WlShmPool, r: wl_shm_pool::Request, pool: &Arc<Pool>, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match r {
            wl_shm_pool::Request::CreateBuffer { id, offset, width, height, stride, .. } => {
                if offset < 0 || width <= 0 || height <= 0 || stride < width.saturating_mul(4) {
                    return p.post_error(wl_shm::Error::InvalidStride, "a buffer of no size");
                }
                init.init(id, Buffer { pool: pool.clone(), at: offset as usize, w: width as u32, h: height as u32, stride: stride as usize });
            }
            wl_shm_pool::Request::Resize { size } => {
                let mut m = lock(&pool.0);
                // SAFETY: as above.
                if let Ok(new) = unsafe { memmap2::MmapOptions::new().len(size.max(1) as usize).map(&m.0) } {
                    m.1 = new;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlBuffer, Buffer> for Comp {
    fn request(_: &mut Self, _: &Client, _: &WlBuffer, _: wl_buffer::Request, _: &Buffer, _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Comp {
    fn request(_: &mut Self, _: &Client, _: &xdg_wm_base::XdgWmBase, r: xdg_wm_base::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match r {
            xdg_wm_base::Request::CreatePositioner { id } => {
                init.init(id, ());
            }
            xdg_wm_base::Request::GetXdgSurface { id, surface } => {
                init.init(id, surface);
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, WlSurface> for Comp {
    fn request(c: &mut Self, _: &Client, x: &xdg_surface::XdgSurface, r: xdg_surface::Request, s: &WlSurface, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match r {
            xdg_surface::Request::GetToplevel { id } => {
                let top = init.init(id, ());
                c.tops.push(Top { surface: s.clone(), xdg: x.clone(), top, told: None, shown: false });
            }
            // lite-ui has none: its menus are in the window.
            xdg_surface::Request::GetPopup { id, .. } => init.init(id, ()).popup_done(),
            _ => {}
        }
    }
}

impl Dispatch<fsm::WpFractionalScaleManagerV1, ()> for Comp {
    fn request(c: &mut Self, _: &Client, _: &fsm::WpFractionalScaleManagerV1, r: fsm::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        if let fsm::Request::GetFractionalScale { id, surface } = r {
            let s = init.init(id, ());
            s.preferred_scale(c.n);
            c.scales.push((s, surface));
        }
    }
}

impl Dispatch<vpr::WpViewporter, ()> for Comp {
    fn request(_: &mut Self, _: &Client, _: &vpr::WpViewporter, r: vpr::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        // The picture has the screen's own pixels: nothing is stretched.
        if let vpr::Request::GetViewport { id, .. } = r {
            init.init(id, ());
        }
    }
}

impl GlobalDispatch<wl_output::WlOutput, ()> for Comp {
    fn bind(c: &mut Self, _: &DisplayHandle, _: &Client, r: New<wl_output::WlOutput>, _: &(), init: &mut DataInit<'_, Self>) {
        let o = init.init(r, ());
        o.geometry(0, 0, 0, 0, wl_output::Subpixel::None, "Lite".into(), "phone".into(), wl_output::Transform::Normal);
        o.mode(wl_output::Mode::Current, c.px.0 as i32, c.px.1 as i32, (1000.0 / c.frame.as_secs_f32()) as i32);
        if o.version() >= 2 {
            o.scale((c.n as i32 + 60) / 120);
        }
        if o.version() >= 4 {
            o.name("phone".into());
        }
        if o.version() >= 2 {
            o.done();
        }
    }
}

impl GlobalDispatch<wl_seat::WlSeat, ()> for Comp {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, r: New<wl_seat::WlSeat>, _: &(), init: &mut DataInit<'_, Self>) {
        let s = init.init(r, ());
        s.capabilities(wl_seat::Capability::Touch | wl_seat::Capability::Keyboard);
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Comp {
    fn request(c: &mut Self, _: &Client, _: &wl_seat::WlSeat, r: wl_seat::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match r {
            wl_seat::Request::GetTouch { id } => c.touches.push(init.init(id, ())),
            wl_seat::Request::GetPointer { id } => {
                init.init(id, ());
            }
            wl_seat::Request::GetKeyboard { id } => {
                let k = init.init(id, ());
                c.keymap(&k);
                if k.version() >= 4 {
                    // The phone's keyboard repeats by itself.
                    k.repeat_info(0, 0);
                }
                if let Some(s) = c.focus.clone().filter(|s| same(&k, s)) {
                    let serial = c.serial();
                    k.enter(serial, &s, Vec::new());
                }
                c.keyboards.push(k);
            }
            _ => {}
        }
    }
}

impl Dispatch<tim::ZwpTextInputManagerV3, ()> for Comp {
    fn request(c: &mut Self, _: &Client, _: &tim::ZwpTextInputManagerV3, r: tim::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        if let tim::Request::GetTextInput { id, .. } = r {
            let t = init.init(id, ());
            if let Some(s) = c.focus.clone().filter(|s| same(&t, s)) {
                t.enter(&s);
            }
            c.fields.push(t);
        }
    }
}

impl Dispatch<ti::ZwpTextInputV3, ()> for Comp {
    fn request(c: &mut Self, _: &Client, _: &ti::ZwpTextInputV3, r: ti::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {
        match r {
            ti::Request::Enable => c.field_next = Some((0, 0, 0, 0)),
            ti::Request::Disable => c.field_next = None,
            ti::Request::SetCursorRectangle { x, y, width, height } if c.field_next.is_some() => c.field_next = Some((x, y, width, height)),
            ti::Request::Commit => c.fielded(),
            _ => {}
        }
    }
}

impl Dispatch<dcm::ZwlrDataControlManagerV1, ()> for Comp {
    fn request(c: &mut Self, _: &Client, _: &dcm::ZwlrDataControlManagerV1, r: dcm::Request, _: &(), dh: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match r {
            dcm::Request::CreateDataSource { id } => {
                init.init(id, ());
            }
            dcm::Request::GetDataDevice { id, .. } => {
                let d = init.init(id, ());
                c.offer_to(dh, &d);
                c.devices.push(d);
            }
            _ => {}
        }
    }
}

impl Dispatch<dcs::ZwlrDataControlSourceV1, ()> for Comp {
    fn request(_: &mut Self, _: &Client, _: &dcs::ZwlrDataControlSourceV1, _: dcs::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
}

impl Dispatch<dcd::ZwlrDataControlDeviceV1, ()> for Comp {
    fn request(c: &mut Self, _: &Client, _: &dcd::ZwlrDataControlDeviceV1, r: dcd::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {
        let dcd::Request::SetSelection { source: Some(s) } = r else { return };
        let Ok((from, to)) = std::io::pipe() else { return };
        s.send(MIMES[0].into(), to.as_fd());
        if let Some(old) = c.source.replace(s).filter(Resource::is_alive) {
            old.cancelled();
        }
        let (tell, bell) = (c.copied.clone(), c.bell.clone());
        std::thread::spawn(move || {
            let mut t = Vec::new();
            if from.take(MOST).read_to_end(&mut t).is_ok() && !t.is_empty() {
                let _ = tell.send(String::from_utf8_lossy(&t).into_owned());
                let _ = (&*bell).write(&[1]);
            }
        });
    }
}

impl Dispatch<dco::ZwlrDataControlOfferV1, ()> for Comp {
    fn request(c: &mut Self, _: &Client, _: &dco::ZwlrDataControlOfferV1, r: dco::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {
        if let dco::Request::Receive { fd, .. } = r {
            c.pastes.push(fd);
            (c.news)(News::Paste);
        }
    }
}
