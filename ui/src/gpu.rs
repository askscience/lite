//! Dots drawn by the graphics card, on a transparent surface of their own right above the
//! app's: a picture of thousands of moving dots costs the processor a list of numbers.
//!
//! The card's driver cannot be opened by a static program, so `lite-gl` does it
//! (`gl/README.md`) and hands back buffers that the compositor shows. Without that program,
//! without a card, or when anything about it fails, there is no [`Layer`], or it says
//! [`Drawn::Broken`]: the same dots go on the app's own canvas, and look the same. Code that
//! paints dots takes a [`Paper`], which is either.
//!
//! ```ignore
//! let mut layer = Layer::new(&win.ui.wl)?;                     // None: draw it yourself
//! if layer.ready(win.ui.device_size(), win.ui.size()) {        // each turn; takes a moment
//!     let mut dots = List::new(win.ui.scale());
//!     field.paint(&mut dots, &spot);
//!     layer.draw(dots);                                        // with the parent's next commit
//! }
//! ```

use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::Ordering;

use lite_gl::{halves, whole, Cut, Dot, ARGB8888, BUFFERS, CUTS, DOTS, DOTS_AT, MEMORY};
use memmap2::MmapMut;
use resvg::tiny_skia::Color;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_client::protocol::wl_subsurface::WlSubsurface;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_buffer_params_v1::{self as params, ZwpLinuxBufferParamsV1};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_feedback_v1::{self as feedback, ZwpLinuxDmabufFeedbackV1};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::{self as dmabuf, ZwpLinuxDmabufV1};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

use crate::canvas::Canvas;
use crate::stamp::Dots;
use crate::surface::BufFlag;

/// A rounded rectangle, in logical pixels: `x, y, w, h, radius`.
pub type Clip = (f32, f32, f32, f32, f32);

/// What dots are laid on: a canvas, or the list for the card.
pub trait Paper {
    /// Whether something there could be seen.
    fn sees(&self, x: f32, y: f32, w: f32, h: f32) -> bool;
    /// Dots of a color, seen only inside `clip`.
    fn pen(&mut self, color: Color, clip: Option<Clip>) -> Pen<'_>;
    /// The list, when it is one: dots can be added as they were made before.
    fn list(&mut self) -> Option<&mut List> {
        None
    }
}

pub struct Pen<'a> {
    on: On<'a>,
    s: f32,
    ox: f32,
    oy: f32,
    clip: Option<Clip>,
}

enum On<'a> {
    Canvas(Dots<'a>),
    List(&'a mut List, [u8; 3]),
}

impl Paper for Canvas<'_> {
    fn sees(&self, x: f32, y: f32, w: f32, h: f32) -> bool {
        self.visible(x, y, w, h)
    }

    fn pen(&mut self, color: Color, clip: Option<Clip>) -> Pen<'_> {
        let s = self.scale();
        let (ox, oy) = (self.origin().0 as f32, self.origin().1 as f32);
        let (w, h) = (self.raw_width() as i32, self.raw_height() as i32);
        let clip = clip.map(|(x, y, w, h, r)| (x * s - ox, y * s - oy, w * s, h * s, r * s));
        Pen { on: On::Canvas(Dots::new(self.data_mut(), w, h, color)), s, ox, oy, clip }
    }
}

impl Paper for List {
    fn sees(&self, _: f32, _: f32, _: f32, _: f32) -> bool {
        true
    }

    fn list(&mut self) -> Option<&mut List> {
        Some(self)
    }

    fn pen(&mut self, color: Color, clip: Option<Clip>) -> Pen<'_> {
        let s = self.s;
        let area = clip.map_or([0.0; 5], |(x, y, w, h, r)| [x * s, y * s, w * s, h * s, r * s]);
        if self.cuts.last().is_none_or(|c| c.count > 0) {
            self.cuts.push(Cut { area, count: 0 });
        } else if let Some(c) = self.cuts.last_mut() {
            c.area = area;
        }
        let c = color.to_color_u8();
        Pen { on: On::List(self, [c.red(), c.green(), c.blue()]), s, ox: 0.0, oy: 0.0, clip: None }
    }
}

impl Pen<'_> {
    /// The next dots have this color.
    pub fn ink(&mut self, color: Color) {
        match &mut self.on {
            On::Canvas(d) => d.ink(color),
            On::List(_, c) => {
                let u = color.to_color_u8();
                *c = [u.red(), u.green(), u.blue()];
            }
        }
    }

    /// Whether a row of dots is on what is painted now.
    pub fn row(&self, y: f32, reach: f32) -> bool {
        match &self.on {
            On::Canvas(d) => {
                let (y, r) = (y * self.s - self.oy, reach * self.s);
                y + r > 0.0 && y - r < d.h as f32
            }
            On::List(..) => true,
        }
    }

    pub fn dot(&mut self, x: f32, y: f32, r: f32, alpha: f32) {
        let (cx, cy, r) = (x * self.s - self.ox, y * self.s - self.oy, r * self.s);
        match &mut self.on {
            On::Canvas(d) => {
                // Only a dot near the edge of its card asks for every pixel whether it is inside.
                match self.clip.filter(|c| rounded(*c, cx, cy) > -r - 1.0) {
                    Some(c) => d.dot_in(cx, cy, r, alpha, |x, y| (0.5 - rounded(c, x, y)).clamp(0.0, 1.0)),
                    None => d.dot(cx, cy, r, alpha),
                }
            }
            On::List(l, [a, b, c]) => {
                l.dots.push(Dot { x: cx, y: cy, r, color: [*a, *b, *c, (alpha.clamp(0.0, 1.0) * 255.0 + 0.5) as u8] });
                if let Some(c) = l.cuts.last_mut() {
                    c.count += 1;
                }
            }
        }
    }
}

/// How far a place is outside a rounded rectangle, below 0 inside.
fn rounded((x, y, w, h, r): Clip, px: f32, py: f32) -> f32 {
    let (dx, dy) = ((px - x - w / 2.0).abs() - w / 2.0 + r, (py - y - h / 2.0).abs() - h / 2.0 + r);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
}

/// The dots of one picture.
#[derive(Clone, Debug, Default)]
pub struct List {
    s: f32,
    cuts: Vec<Cut>,
    dots: Vec<Dot>,
}

impl List {
    /// Empty, for `scale` pixels to a logical one.
    pub fn new(scale: f32) -> List {
        List { s: scale, ..Default::default() }
    }

    pub fn scale(&self) -> f32 {
        self.s
    }

    /// All the dots of another one, for the same scale.
    pub fn add(&mut self, o: &List) {
        self.cuts.extend(o.cuts.iter().filter(|c| c.count > 0));
        self.dots.extend_from_slice(&o.dots);
    }

    pub fn len(&self) -> usize {
        self.dots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.dots.is_empty()
    }

    /// Each cut with its dots.
    fn parts(&self) -> impl Iterator<Item = (&Cut, &[Dot])> {
        let mut from = 0;
        self.cuts.iter().map(move |c| {
            let p = &self.dots[from..from + c.count as usize];
            from += c.count as usize;
            (c, p)
        })
    }
}

/// The pixels some dots touch: `x0, y0, x1, y1`.
fn bounds(dots: &[Dot]) -> [f32; 4] {
    dots.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, d| [b[0].min(d.x - d.r), b[1].min(d.y - d.r), b[2].max(d.x + d.r), b[3].max(d.y + d.r)])
}

/// What of the picture is not as it was.
fn changed(old: &List, new: &List) -> Vec<[i32; 4]> {
    let (mut a, mut b) = (old.parts(), new.parts());
    let mut v = Vec::new();
    loop {
        let (p, q) = (a.next(), b.next());
        if p.is_none() && q.is_none() {
            return v;
        }
        if p == q {
            continue;
        }
        for (_, d) in [p, q].into_iter().flatten().filter(|p| !p.1.is_empty()) {
            let [x0, y0, x1, y1] = bounds(d);
            v.push([x0.floor() as i32 - 1, y0.floor() as i32 - 1, x1.ceil() as i32 + 1, y1.ceil() as i32 + 1]);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    /// It shows with the parent's next commit.
    Shown,
    /// Nothing is different from what is there.
    Same,
    /// The compositor still holds every buffer: at the next turn.
    Later,
    /// The card does not draw: drop the layer and use the canvas from now on.
    Broken,
}

/// What the compositor says of the buffers it takes.
#[derive(Default)]
pub struct Said {
    table: Vec<u8>,
    device: u64,
    modifiers: Vec<u64>,
    made: Vec<(usize, WlBuffer)>,
    failed: bool,
}

macro_rules! no_events {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for Said {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}

no_events!(WlCompositor, WlSubcompositor, WlSubsurface, WlSurface, WlRegion, WpViewporter, WpViewport);

impl Dispatch<WlRegistry, GlobalListContents> for Said {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WlBuffer, BufFlag> for Said {
    fn event(_: &mut Self, _: &WlBuffer, _: <WlBuffer as Proxy>::Event, busy: &BufFlag, _: &Connection, _: &QueueHandle<Self>) {
        // Its only event: the compositor let it go.
        busy.0.store(false, Ordering::Release);
    }
}

impl Said {
    fn modifier(&mut self, m: u64) {
        if !self.modifiers.contains(&m) {
            self.modifiers.push(m);
        }
    }
}

impl Dispatch<ZwpLinuxDmabufV1, ()> for Said {
    fn event(s: &mut Self, _: &ZwpLinuxDmabufV1, e: dmabuf::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let dmabuf::Event::Modifier { format: ARGB8888, modifier_hi, modifier_lo } = e {
            s.modifier(whole(modifier_hi, modifier_lo));
        }
    }
}

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for Said {
    fn event(s: &mut Self, _: &ZwpLinuxDmabufFeedbackV1, e: feedback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match e {
            feedback::Event::FormatTable { fd, size } => {
                // The file's place is shared with the others who read it: it is mapped.
                // SAFETY: the compositor does not change a table it handed out.
                let map = unsafe { memmap2::MmapOptions::new().len(size as usize).map_copy_read_only(&fd) };
                s.table = map.map(|m| m.to_vec()).unwrap_or_default();
            }
            feedback::Event::MainDevice { device } => s.device = device.try_into().map(u64::from_ne_bytes).unwrap_or(0),
            feedback::Event::TrancheFormats { indices } => {
                for i in indices.chunks_exact(2).map(|b| u16::from_ne_bytes([b[0], b[1]]) as usize * 16) {
                    let Some(row) = s.table.get(i..i + 16) else { continue };
                    let format = u32::from_ne_bytes(row[..4].try_into().unwrap());
                    let modifier = u64::from_ne_bytes(row[8..].try_into().unwrap());
                    if format == ARGB8888 {
                        s.modifier(modifier);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpLinuxBufferParamsV1, usize> for Said {
    fn event(s: &mut Self, p: &ZwpLinuxBufferParamsV1, e: params::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        match e {
            params::Event::Created { buffer } => s.made.push((*i, buffer)),
            _ => s.failed = true,
        }
        p.destroy();
    }

    event_created_child!(Said, ZwpLinuxBufferParamsV1, [
        params::EVT_CREATED_OPCODE => (WlBuffer, BufFlag::default()),
    ]);
}

/// Where `lite-gl` is; `LITE_GL` names another, or none.
fn program() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LITE_GL") {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    let near = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("lite-gl")));
    // One for each C library: the driver it opens uses the system's.
    let libc = if Path::new("/lib/libc.musl-x86_64.so.1").exists() || Path::new("/usr/lib/libc.musl-x86_64.so.1").exists() { "musl" } else { "gnu" };
    [Some(PathBuf::from(format!("/usr/lib/lite/lite-gl-{libc}"))), near].into_iter().flatten().find(|p| p.is_file())
}

/// The surface of the dots.
pub struct Layer {
    queue: EventQueue<Said>,
    qh: QueueHandle<Said>,
    said: Said,
    dmabuf: ZwpLinuxDmabufV1,
    wl: WlSurface,
    sub: WlSubsurface,
    vp: WpViewport,
    child: Child,
    socket: OwnedFd,
    memory: MmapMut,
    /// Handed over with the first size.
    file: Option<OwnedFd>,
    size: (u32, u32),
    /// Buffers of an earlier size still to come from `lite-gl`.
    stale: usize,
    due: usize,
    buffers: Vec<Option<WlBuffer>>,
    last: List,
    shown: bool,
    broken: bool,
}

impl Layer {
    /// On `parent`, on a queue of its own of the same connection. `None` where the card
    /// cannot be used for sure.
    pub fn new(parent: &WlSurface) -> Option<Layer> {
        let program = program()?;
        let conn = Connection::from_backend(parent.backend().upgrade()?);
        let (globals, mut queue) = registry_queue_init::<Said>(&conn).ok()?;
        let qh = queue.handle();
        let dmabuf: ZwpLinuxDmabufV1 = globals.bind(&qh, 3..=4, ()).ok()?;
        let compositor: WlCompositor = globals.bind(&qh, 4..=6, ()).ok()?;
        let subs: WlSubcompositor = globals.bind(&qh, 1..=1, ()).ok()?;
        let views: WpViewporter = globals.bind(&qh, 1..=1, ()).ok()?;
        let mut said = Said::default();
        let asked = (dmabuf.version() >= 4).then(|| dmabuf.get_default_feedback(&qh, ()));
        queue.roundtrip(&mut said).ok()?;
        if let Some(f) = asked {
            f.destroy();
        }
        if said.modifiers.is_empty() {
            return None;
        }
        let file = rustix::fs::memfd_create("lite-dots", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        rustix::fs::ftruncate(&file, MEMORY as u64).ok()?;
        // SAFETY: ours; the other side only reads numbers from it.
        let memory = unsafe { MmapMut::map_mut(&file) }.ok()?;
        let mut pair = [0; 2];
        // SAFETY: two new descriptors, owned from here on.
        let (socket, theirs) = unsafe {
            if libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, pair.as_mut_ptr()) != 0 {
                return None;
            }
            (OwnedFd::from_raw_fd(pair[0]), OwnedFd::from_raw_fd(pair[1]))
        };
        let raw: RawFd = theirs.as_raw_fd();
        let mut c = Command::new(program);
        // SAFETY: only calls that are allowed between fork and exec.
        unsafe {
            c.pre_exec(move || {
                let r = if raw == 3 { libc::fcntl(3, libc::F_SETFD, 0) } else { libc::dup2(raw, 3) };
                if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
            });
        }
        let child = c.spawn().ok()?;
        let wl = compositor.create_surface(&qh, ());
        let sub = subs.get_subsurface(&wl, parent, &qh, ());
        sub.set_sync();
        let none = compositor.create_region(&qh, ());
        wl.set_input_region(Some(&none));
        none.destroy();
        let vp = views.get_viewport(&wl, &qh, ());
        Some(Layer { queue, qh, said, dmabuf, wl, sub, vp, child, socket, memory, file: Some(file), size: (0, 0), stale: 0, due: 0, buffers: Vec::new(), last: List::default(), shown: false, broken: false })
    }

    /// Asks for buffers of `size` pixels, shown as `logical` ones, and says whether they are
    /// there: call it at every turn.
    pub fn ready(&mut self, size: (u32, u32), logical: (u32, u32)) -> bool {
        if self.broken || size.0 == 0 || size.1 == 0 || self.queue.dispatch_pending(&mut self.said).is_err() || self.said.failed {
            self.broken |= self.said.failed;
            return false;
        }
        if size != self.size {
            self.stale += self.due;
            self.due = BUFFERS;
            self.let_go();
            self.said.made.drain(..).for_each(|b| b.1.destroy());
            self.buffers = vec![None; BUFFERS];
            self.size = size;
            self.last = List::default();
            self.vp.set_destination(logical.0.max(1) as i32, logical.1.max(1) as i32);
            let ([dh, dl], n) = (halves(self.said.device), self.said.modifiers.len().min(400));
            let mut m = vec![lite_gl::SIZE, size.0, size.1, dh, dl, n as u32];
            m.extend(self.said.modifiers[..n].iter().flat_map(|m| halves(*m)));
            let file = self.file.take();
            let fds: Vec<i32> = file.iter().map(AsRawFd::as_raw_fd).collect();
            self.broken |= !lite_gl::send(self.socket.as_raw_fd(), &m, &fds);
        }
        while self.due + self.stale > 0 && !self.broken {
            let Some((m, fds)) = lite_gl::receive(self.socket.as_raw_fd(), 0) else {
                // Nothing yet, or nobody there.
                self.broken = self.child.try_wait().map_or(true, |s| s.is_some());
                break;
            };
            // SAFETY: descriptors just received.
            let fds: Vec<OwnedFd> = fds.into_iter().map(|f| unsafe { OwnedFd::from_raw_fd(f) }).collect();
            let [lite_gl::READY, i, _, high, low, ref planes @ ..] = m[..] else {
                self.broken = true;
                break;
            };
            if self.stale > 0 {
                self.stale -= 1;
                continue;
            }
            self.due -= 1;
            let p = self.dmabuf.create_params(&self.qh, i as usize);
            for (n, (f, at)) in fds.iter().zip(planes.chunks_exact(2)).enumerate() {
                p.add(f.as_fd(), n as u32, at[0], at[1], high, low);
            }
            p.create(size.0 as i32, size.1 as i32, ARGB8888, params::Flags::empty());
        }
        for (i, b) in self.said.made.drain(..) {
            // One of an earlier size may come late: that place is taken again.
            match self.buffers.get_mut(i) {
                Some(place) if self.due == 0 || place.is_none() => {
                    if let Some(old) = place.replace(b) {
                        old.destroy();
                    }
                }
                _ => b.destroy(),
            }
        }
        !self.broken && self.due == 0 && self.stale == 0 && self.buffers.iter().all(Option::is_some)
    }

    /// For what goes between it and the parent.
    pub fn surface(&self) -> &WlSurface {
        &self.wl
    }

    pub fn broken(&self) -> bool {
        self.broken
    }

    /// Draws `list` and hands it to the compositor, which waits for the parent's commit. It
    /// takes the card some milliseconds, in which the processor rests.
    pub fn draw(&mut self, list: List) -> Drawn {
        let mut areas = changed(&self.last, &list);
        if self.shown && areas.is_empty() {
            return Drawn::Same;
        }
        let free = |b: &WlBuffer| b.data::<BufFlag>().is_some_and(|f| !f.0.load(Ordering::Acquire));
        let Some(i) = self.buffers.iter().position(|b| b.as_ref().is_some_and(free)) else { return Drawn::Later };
        let many = list.dots.len().min(DOTS);
        // SAFETY: plain numbers without gaps between them.
        let (cuts, dots) = unsafe {
            let bytes = |p: *const u8, n: usize| std::slice::from_raw_parts(p, n);
            let n = list.cuts.len().min(CUTS);
            (bytes(list.cuts.as_ptr().cast(), n * size_of::<Cut>()), bytes(list.dots.as_ptr().cast(), many * size_of::<Dot>()))
        };
        self.memory[..cuts.len()].copy_from_slice(cuts);
        self.memory[DOTS_AT..DOTS_AT + dots.len()].copy_from_slice(dots);
        let from = std::time::Instant::now();
        let s = self.socket.as_raw_fd();
        let done = lite_gl::send(s, &[lite_gl::DRAW, i as u32, list.cuts.len().min(CUTS) as u32], &[]) && lite_gl::receive(s, 1000).is_some_and(|(m, _)| m == [lite_gl::DONE, i as u32]);
        let Some(b) = self.buffers[i].as_ref().filter(|_| done) else {
            self.broken = true;
            return Drawn::Broken;
        };
        crate::trace::line(|| serde_json::json!({ "t": "dots", "n": many, "ms": (from.elapsed().as_secs_f32() * 1e5).round() / 100.0 }));
        if let Some(f) = b.data::<BufFlag>() {
            f.0.store(true, Ordering::Release);
        }
        self.wl.attach(Some(b), 0, 0);
        if !self.shown || areas.len() > 12 {
            areas = vec![[0, 0, i32::MAX, i32::MAX]];
        }
        for [x0, y0, x1, y1] in areas {
            self.wl.damage_buffer(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0));
        }
        self.wl.commit();
        self.shown = true;
        self.last = list;
        Drawn::Shown
    }

    /// Takes the dots away with the parent's next commit.
    pub fn hide(&mut self) {
        if self.shown {
            self.wl.attach(None, 0, 0);
            self.wl.commit();
            self.shown = false;
        }
    }

    fn let_go(&mut self) {
        self.hide();
        self.buffers.drain(..).flatten().for_each(|b| b.destroy());
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        self.let_go();
        self.said.made.drain(..).for_each(|b| b.1.destroy());
        self.vp.destroy();
        self.sub.destroy();
        self.wl.destroy();
        self.dmabuf.destroy();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_cut_that_changed_is_shown_again() {
        let red = Color::from_rgba8(255, 0, 0, 255);
        let make = |x: f32| {
            let mut l = List::new(2.0);
            l.pen(red, None).dot(10.0, 10.0, 2.0, 1.0);
            // A pen that draws nothing leaves nothing.
            l.pen(red, None);
            l.pen(red, Some((50.0, 50.0, 40.0, 40.0, 4.0))).dot(x, 60.0, 2.0, 0.5);
            l
        };
        let (a, b) = (make(60.0), make(62.0));
        assert_eq!((a.cuts.len(), a.len()), (2, 2));
        assert_eq!(a.cuts[1].area, [100.0, 100.0, 80.0, 80.0, 8.0]);
        assert_eq!(a.dots[1].color, [255, 0, 0, 128]);
        assert!(changed(&a, &make(60.0)).is_empty());
        assert_eq!(changed(&a, &b), [[115, 115, 125, 125], [119, 115, 129, 125]]);
        assert_eq!(changed(&a, &List::new(2.0)).len(), 2);
    }
}
