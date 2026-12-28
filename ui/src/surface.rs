//! wl_shm surfaces drawn on the CPU.
//!
//! A [`Surface`] keeps the whole picture in a back buffer and repaints only the
//! damaged area. Each wl_buffer remembers which area it misses since it was last
//! shown, so a frame copies just that area (the damage of this frame and of the
//! frames that buffer skipped). When the compositor takes RGBA (`ABGR8888`), the copy
//! is a plain memcpy of rows; otherwise each pixel's red and blue are swapped.
//!
//! A window being resized gets another size with every step. Its shared memory is
//! kept and only grows, with room to spare, so a step makes a new wl_buffer over
//! memory it already has instead of asking for more ([`room`]).
//!
//! Animations ask for a frame callback with each frame and draw the next one when it
//! arrives: one frame per display refresh, none while the compositor is not showing
//! the surface, and no CPU at all once the motion ends.

use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use memmap2::MmapMut;
use resvg::tiny_skia::PixmapMut;
use wayland_client::protocol::wl_buffer::{self, WlBuffer};
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
pub use wayland_protocols::wp::alpha_modifier::v1::client::wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1 as AlphaSurface;
pub use wayland_protocols::wp::alpha_modifier::v1::client::wp_alpha_modifier_v1::WpAlphaModifierV1 as AlphaManager;
pub use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;

use crate::canvas::Canvas;
use crate::geom::{IRect, R};
use crate::motion;

/// Receives the events lite-ui handles; see [`crate::delegate_ui!`].
pub struct Ui;

/// Set while the compositor holds a buffer.
#[derive(Clone, Default)]
pub struct BufFlag(pub(crate) Arc<AtomicBool>);

/// Set while a frame callback is pending.
#[derive(Clone, Default)]
pub struct FrameFlag(Arc<AtomicBool>);

pub struct PoolData;

static ABGR: AtomicBool = AtomicBool::new(false);

/// `LITE_UI_TRACE=1` prints the area and time of every frame on stderr.
fn trace() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var_os("LITE_UI_TRACE").is_some())
}

/// Whether buffers go to the compositor as RGBA, with no per-pixel conversion.
pub fn zero_copy() -> bool {
    ABGR.load(Ordering::Relaxed) && std::env::var_os("LITE_UI_SWIZZLE").is_none()
}

impl<D> Dispatch<WlShm, (), D> for Ui
where
    D: Dispatch<WlShm, ()>,
{
    fn event(_: &mut D, _: &WlShm, event: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<D>) {
        if let wl_shm::Event::Format { format: WEnum::Value(wl_shm::Format::Abgr8888) } = event {
            ABGR.store(true, Ordering::Relaxed);
        }
    }
}

impl<D> Dispatch<WlShmPool, PoolData, D> for Ui
where
    D: Dispatch<WlShmPool, PoolData>,
{
    fn event(_: &mut D, _: &WlShmPool, _: <WlShmPool as wayland_client::Proxy>::Event, _: &PoolData, _: &Connection, _: &QueueHandle<D>) {}
}

impl<D> Dispatch<WlBuffer, BufFlag, D> for Ui
where
    D: Dispatch<WlBuffer, BufFlag>,
{
    fn event(_: &mut D, _: &WlBuffer, event: wl_buffer::Event, flag: &BufFlag, _: &Connection, _: &QueueHandle<D>) {
        if let wl_buffer::Event::Release = event {
            flag.0.store(false, Ordering::Release);
        }
    }
}

impl<D> Dispatch<WlCallback, FrameFlag, D> for Ui
where
    D: Dispatch<WlCallback, FrameFlag>,
{
    fn event(_: &mut D, _: &WlCallback, event: wl_callback::Event, flag: &FrameFlag, _: &Connection, _: &QueueHandle<D>) {
        if let wl_callback::Event::Done { callback_data } = event {
            flag.0.store(false, Ordering::Release);
            crate::anim::frame_done(callback_data);
        }
    }
}

impl<D> Dispatch<AlphaManager, (), D> for Ui
where
    D: Dispatch<AlphaManager, ()>,
{
    fn event(_: &mut D, _: &AlphaManager, _: <AlphaManager as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<D>) {}
}

impl<D> Dispatch<AlphaSurface, (), D> for Ui
where
    D: Dispatch<AlphaSurface, ()>,
{
    fn event(_: &mut D, _: &AlphaSurface, _: <AlphaSurface as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<D>) {}
}

struct Buf {
    wl: WlBuffer,
    /// The size `wl` was made for.
    size: (u32, u32),
    file: std::fs::File,
    pool: WlShmPool,
    map: MmapMut,
    busy: BufFlag,
    /// Area that changed since this buffer was last filled.
    stale: Vec<IRect>,
}

impl Buf {
    fn destroy(self) {
        self.wl.destroy();
        self.pool.destroy();
    }
}

/// How many bytes to hold for a picture of `need` when `have` are held: as they are
/// while it fits and does not waste most of them; growing past what was held, a
/// quarter more than needed, so a window pulled larger asks again only now and then.
/// A first picture gets just its size.
fn room(have: usize, need: usize) -> usize {
    if have == 0 || need < have / 3 {
        need
    } else if need <= have {
        have
    } else {
        need + need / 4
    }
}

/// The most buffers a surface uses; with three, a frame never waits on the compositor.
const MAX_BUFS: usize = 3;
/// The most separate damaged areas a frame paints; more are merged (the pair that
/// grows least first). Painting two small cards costs less than their bounding box.
const MAX_AREAS: usize = 8;

pub struct Surface {
    pub wl: WlSurface,
    /// Size in logical pixels (what the compositor configures, what the app lays out).
    w: u32,
    h: u32,
    /// Device pixels per logical pixel, and the buffer size in device pixels.
    s: f32,
    dw: u32,
    dh: u32,
    /// For fractional scales: the buffer is shown at the logical size.
    viewport: Option<WpViewport>,
    /// What the compositor was last told: buffer scale, viewport destination.
    told: (i32, (u32, u32)),
    back: Vec<u8>,
    scratch: Vec<u8>,
    bufs: Vec<Buf>,
    damage: Vec<IRect>,
    frame: FrameFlag,
    abgr: bool,
    alpha: Option<(AlphaSurface, u32)>,
    mapped: bool,
    /// The next frame asks for a frame callback even with nothing moving.
    pace: bool,
    /// When the last frame was drawn (traces only: the gap between frames).
    last: Option<std::time::Instant>,
    /// What the controls painted here say of themselves ([`crate::motion`]).
    pub(crate) stage: motion::Stage,
    /// The picture going over to a new one, its last frames still to come.
    turn: Option<motion::Turn>,
    budget: motion::Budget,
    /// The buffer on screen, as its place in `bufs`.
    front: Option<usize>,
    /// The text field with the focus ([`crate::written`]).
    pub(crate) written: Option<R>,
    /// The parts that scrolled since the last frame ([`crate::slide`]).
    slides: crate::slide::Marks,
}

impl Surface {
    pub fn new(wl: WlSurface) -> Surface {
        Surface { wl, w: 0, h: 0, s: 1.0, dw: 0, dh: 0, viewport: None, told: (1, (0, 0)), last: None, back: Vec::new(), scratch: Vec::new(), bufs: Vec::new(), damage: Vec::new(), frame: FrameFlag::default(), abgr: zero_copy(), alpha: None, mapped: false, pace: false, stage: motion::Stage::default(), turn: None, budget: motion::Budget::default(), front: None, written: None, slides: crate::slide::Marks::default() }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    pub fn width(&self) -> u32 {
        self.w
    }

    pub fn height(&self) -> u32 {
        self.h
    }

    /// Device pixels per logical pixel.
    pub fn scale(&self) -> f32 {
        self.s
    }

    /// The buffer size in device pixels.
    pub fn device_size(&self) -> (u32, u32) {
        (self.dw, self.dh)
    }

    /// Lets the surface show a buffer of any size at its logical size (a
    /// fractional scale). Without one, only integer scales are used.
    pub fn set_viewport(&mut self, vp: WpViewport) {
        self.viewport = Some(vp);
    }

    /// Whether the surface can take a fractional scale.
    pub fn has_viewport(&self) -> bool {
        self.viewport.is_some()
    }

    /// Sets the scale the surface is drawn at (from the compositor's preferred
    /// scale). Returns whether it changed (then all of it is repainted, at the new
    /// resolution, with the next frame).
    pub fn set_scale(&mut self, s: f32) -> bool {
        let s = if s > 0.0 { s } else { 1.0 };
        // Without a viewport the buffer scale is an integer: round up, the
        // compositor scales down (sharper than scaling up).
        let s = if self.viewport.is_none() { s.ceil() } else { s };
        if s == self.s {
            return false;
        }
        self.s = s;
        let (w, h) = (self.w, self.h);
        self.w = 0;
        self.h = 0;
        if w > 0 && h > 0 {
            self.resize(w, h);
        }
        true
    }

    /// Sets the size from a configure (logical pixels). Returns whether it
    /// changed (then all of it is repainted).
    pub fn resize(&mut self, w: u32, h: u32) -> bool {
        if (w, h) == (self.w, self.h) {
            return false;
        }
        self.w = w;
        self.h = h;
        self.dw = dev_len(w, self.s);
        self.dh = dev_len(h, self.s);
        // What is in it does not matter: all of it is painted again.
        let need = self.dw as usize * self.dh as usize * 4;
        let hold = room(self.back.len(), need);
        if hold != self.back.len() {
            self.back = Vec::new();
            self.back = vec![0; hold];
        }
        self.damage.clear();
        self.invalidate_all();
        self.rest();
        true
    }

    /// Ends every motion: the next picture is there at once.
    fn rest(&mut self) {
        self.turn = None;
        self.front = None;
        self.stage.reset();
    }

    /// Marks `r` (logical surface pixels) for repainting.
    pub fn invalidate(&mut self, r: R) {
        let s = self.s;
        let r = if s == 1.0 { r } else { (r.0 * s, r.1 * s, r.2 * s, r.3 * s) };
        if let Some(d) = IRect::cover(r, self.dw, self.dh) {
            add_area(&mut self.damage, d);
        }
    }

    /// A part scrolls: repaints it, moving what it shows already.
    pub(crate) fn scroll(&mut self, m: crate::slide::Mark) {
        let pane = self.stage.pane(m.view);
        self.slides.ask(m, pane);
    }

    /// Moves in the back buffer what scrolled, and marks what is left to paint. What must
    /// be painted whole is marked whole. Returns the areas that moved.
    fn slide(&mut self) -> Vec<(IRect, R, f32)> {
        let mut moved = Vec::new();
        for crate::slide::Mark { view, offset, rows, moves, .. } in self.slides.take() {
            let size = (self.dw, self.dh);
            let pane = self.stage.pane(view);
            let fixed = self.stage.fixed_over(view);
            let step = pane.filter(|_| moves).zip(fixed.as_ref()).and_then(|(p, fixed)| crate::slide::step(p, offset, self.s, size, rows, fixed, &self.damage));
            let Some(step) = step else {
                if trace() {
                    let why = match (moves, pane, &fixed) {
                        (false, ..) => "its surface, the ring or the glass does not let it",
                        (_, None, _) => "it was not painted yet",
                        (_, _, None) => "something lies over it",
                        _ => "the step does not suit",
                    };
                    eprintln!("lite-ui: scroll {view:?} {:?} to {offset} painted whole: {why}, damage {:?}", pane.map(|p| p.offset), self.damage);
                }
                self.invalidate(view);
                continue;
            };
            crate::slide::shift(&mut self.back, self.dw as usize * 4, step.area, step.up);
            self.stage.slide(view, step.up as f32 / self.s);
            if step.up != 0 {
                moved.push((step.area, pane.map_or(view, |p| p.view), offset));
            }
            for d in step.paint {
                add_area(&mut self.damage, d);
            }
        }
        moved
    }

    pub fn invalidate_all(&mut self) {
        if self.dw > 0 && self.dh > 0 {
            self.damage.clear();
            self.damage.push(IRect::full(self.dw, self.dh));
        }
    }

    /// Tells the compositor how the buffer maps to the surface, when that changed.
    fn tell_scale(&mut self) {
        match &self.viewport {
            Some(vp) => {
                let dest = (self.w, self.h);
                if self.told.1 != dest {
                    vp.set_destination(dest.0 as i32, dest.1 as i32);
                    self.told.1 = dest;
                }
            }
            None => {
                let k = self.s as i32;
                if self.told.0 != k {
                    self.wl.set_buffer_scale(k);
                    self.told.0 = k;
                }
            }
        }
    }

    /// Shows the last picture at the size of the last [`Surface::resize`] until the
    /// next frame is painted, so the edges stay under the pointer.
    pub fn stretch(&mut self) {
        if self.mapped && self.viewport.is_some() {
            self.tell_scale();
            self.wl.commit();
        }
    }

    /// Has the next frame wait for the one before to be shown, as an animation's do.
    pub fn pace(&mut self, on: bool) {
        self.pace |= on;
    }

    pub fn paced(&self) -> bool {
        self.pace
    }

    /// Whether something waits to be painted.
    pub fn dirty(&self) -> bool {
        !self.damage.is_empty() || !self.slides.is_empty() || self.turn.is_some()
    }

    /// Whether a picture has been attached (the surface is on screen).
    pub fn shown(&self) -> bool {
        self.mapped
    }

    /// Takes the picture off screen but keeps buffers and back buffer, so showing it
    /// again costs no allocation (fresh shared memory pages are slow to touch). The
    /// shell role then needs its initial commit and configure again.
    pub fn unmap(&mut self) {
        self.wl.attach(None, 0, 0);
        self.wl.commit();
        self.mapped = false;
        // A frame callback still pending will not come for an unmapped surface.
        self.frame = FrameFlag::default();
        self.invalidate_all();
        self.rest();
    }

    /// How long until loading blocks take their next step; none while the window is
    /// hidden (its last frame callback is still out).
    pub(crate) fn glow_in(&self) -> Option<std::time::Duration> {
        if self.frame_pending() { None } else { self.stage.glow_in() }
    }

    /// Marks the loading blocks whose step is due.
    pub(crate) fn glow(&mut self) {
        if self.glow_in().is_some() {
            for r in self.stage.glow() {
                self.invalidate(r);
            }
        }
    }

    /// Whether the last frame callback has not come back yet.
    pub fn frame_pending(&self) -> bool {
        self.frame.0.load(Ordering::Acquire)
    }

    /// Whether `draw` would paint now.
    pub fn ready(&self) -> bool {
        self.dirty() && self.w > 0 && !self.frame_pending()
    }

    /// Lets the compositor fade this surface (see [`Surface::set_opacity`]). Without
    /// an alpha-modifier global, returns false and the caller fades on its own.
    pub fn enable_opacity<D>(&mut self, mgr: Option<&AlphaManager>, qh: &QueueHandle<D>) -> bool
    where
        D: Dispatch<AlphaSurface, ()> + 'static,
    {
        if self.alpha.is_none() {
            if let Some(m) = mgr {
                self.alpha = Some((m.get_surface(&self.wl, qh, ()), u32::MAX));
            }
        }
        self.alpha.is_some()
    }

    /// The opacity the compositor applies to the whole surface, from the next
    /// commit: the picture is not redrawn.
    /// Returns whether it changed (then commit).
    pub fn set_opacity(&mut self, a: f32) -> bool {
        if let Some((s, cur)) = self.alpha.as_mut() {
            let v = (a.clamp(0.0, 1.0) as f64 * u32::MAX as f64).round() as u32;
            if v != *cur {
                s.set_multiplier(v);
                *cur = v;
                return true;
            }
        }
        false
    }

    /// Asks for a frame callback with the next commit.
    pub fn request_frame<D>(&mut self, qh: &QueueHandle<D>)
    where
        D: Dispatch<WlCallback, FrameFlag> + 'static,
    {
        self.frame.0.store(true, Ordering::Release);
        self.wl.frame(qh, self.frame.clone());
    }

    /// Commits surface state (a new margin, say) with a frame callback, without
    /// drawing: for motion the compositor does on its own.
    pub fn commit_frame<D>(&mut self, qh: &QueueHandle<D>)
    where
        D: Dispatch<WlCallback, FrameFlag> + 'static,
    {
        // A surface with no picture yet gets no frame callbacks: waiting for one
        // would stop it from ever drawing.
        if self.shown() {
            self.request_frame(qh);
        }
        self.wl.commit();
    }

    /// Repaints the damaged area with `paint` and shows it. With `animate`, asks for
    /// a frame callback so the next frame of an animation follows the display.
    /// Returns false when nothing was drawn (nothing to do, no free buffer yet, or
    /// the previous frame is still on its way).
    pub fn draw<D>(&mut self, shm: &WlShm, qh: &QueueHandle<D>, animate: bool, mut paint: impl FnMut(&mut Canvas)) -> bool
    where
        D: Dispatch<WlBuffer, BufFlag> + Dispatch<WlShmPool, PoolData> + Dispatch<WlCallback, FrameFlag> + 'static,
    {
        if !self.ready() {
            return false;
        }
        let w = self.dw;
        let Some(idx) = self.free_buffer(shm, qh) else { return false };
        let t0 = trace().then(std::time::Instant::now);
        let moved = if self.slides.is_empty() { Vec::new() } else { self.slide() };
        let mut areas = std::mem::take(&mut self.damage);
        // A wide area costs less painted as full rows: no scratch copy. Not beside a side
        // column: what is in it (a list, a halo) costs more than the copy.
        for d in &mut areas {
            if d.w * 10 >= w * 9 {
                *d = IRect { x: 0, w, ..*d };
            }
        }
        // Widening may make areas overlap: merge them again.
        let mut merged = Vec::with_capacity(areas.len());
        for d in areas.drain(..) {
            add_area(&mut merged, d);
        }
        if !merged.is_empty() {
            let mut panes = self.stage.panes().to_vec();
            for (_, view, offset) in &moved {
                panes.iter_mut().filter(|p| p.view == *view).for_each(|p| p.offset = *offset);
            }
            self.stage.begin();
            motion::enter(&mut self.stage);
            for d in &merged {
                self.paint_area(*d, &mut paint);
            }
            // A page that went further than its pixels (a step nobody marked) is painted whole.
            for p in &panes {
                let s = self.s;
                if !motion::went_on(p, &merged, s) {
                    continue;
                }
                if let Some(d) = IRect::cover((p.view.0 * s, p.view.1 * s, p.view.2 * s, p.view.3 * s), self.dw, self.dh) {
                    self.paint_area(d, &mut paint);
                    add_area(&mut merged, d);
                }
            }
            if !moved.is_empty() && crate::slide::check() {
                self.compare(&mut paint);
            }
            motion::leave(&mut self.stage);
            let s = self.s;
            self.written = crate::written::after(self.written, merged.iter().map(|d| (d.x as f32 / s, d.y as f32 / s, d.w as f32 / s, d.h as f32 / s)));
            if let Some(plan) = self.stage.end(&merged, self.s, (self.w as f32, self.h as f32)) {
                self.begin_turn(plan, &merged);
            }
        }
        self.slides.settle(|view| self.stage.pane(view));
        // What moved is new on the screen as well.
        for (d, ..) in moved {
            add_area(&mut merged, d);
        }
        let now = crate::anim::now();
        // A frame of a motion changes its area whole; its last one is the picture itself.
        let blend = self.turn.as_ref().map(|t| (t.area, t.done(now)));
        if let Some((area, _)) = blend {
            add_area(&mut merged, area);
        }
        let size = (self.dw, self.dh);
        // One of another size is filled whole when it is used.
        for b in self.bufs.iter_mut().filter(|b| b.size == size) {
            for d in &merged {
                add_area(&mut b.stale, *d);
            }
        }
        let t1 = t0.map(|_| std::time::Instant::now());
        let abgr = self.abgr;
        let b = &mut self.bufs[idx];
        let mut copied = 0;
        let moving = blend.filter(|b| !b.1).map(|b| b.0);
        for s in b.stale.drain(..) {
            // What the motion writes next needs no copy.
            if moving.is_some_and(|a| a.x <= s.x && a.y <= s.y && a.x + a.w >= s.x + s.w && a.y + a.h >= s.y + s.h) {
                continue;
            }
            upload(&self.back, &mut b.map, w, s, abgr);
            copied += s.area();
        }
        if let (Some(a), Some(turn)) = (moving, self.turn.as_mut()) {
            turn.frame(now, &motion::Ground { back: &self.back, w, h: size.1, abgr }, &mut b.map);
            copied += a.area();
        }
        self.front = Some(idx);
        if let Some(turn) = self.turn.take_if(|_| blend.is_some_and(|b| b.1)) {
            self.budget.learn(turn.area.area(), turn.frames, turn.took());
            if t0.is_some() {
                eprintln!("lite-ui: motion {}x{} ended after {} frames, {:.0} ms", turn.area.w, turn.area.h, turn.frames, turn.took().as_secs_f64() * 1e3);
            }
        }
        if let (Some(t0), Some(t1)) = (t0, t1) {
            let c = copied;
            let list: Vec<String> = merged.iter().map(|d| format!("{}x{}+{}+{}", d.w, d.h, d.x, d.y)).collect();
            let gap = self.last.map_or(0.0, |l| (t0 - l).as_secs_f64() * 1e3);
            self.last = Some(t0);
            eprintln!(
                "lite-ui: {} paint {:.2} ms, upload {} px {:.2} ms ({}), scale {}, gap {:.1} ms",
                list.join(","),
                (t1 - t0).as_secs_f64() * 1e3,
                c,
                t1.elapsed().as_secs_f64() * 1e3,
                if abgr { "rgba" } else { "swizzle" },
                self.s,
                gap
            );
        }
        b.busy.0.store(true, Ordering::Release);
        self.tell_scale();
        self.wl.attach(Some(&self.bufs[idx].wl), 0, 0);
        for d in &merged {
            self.wl.damage_buffer(d.x as i32, d.y as i32, d.w as i32, d.h as i32);
        }
        self.damage = areas;
        self.pace = false;
        // Parts of controls on their way are painted again with the next frame.
        let parts = self.stage.moving();
        for r in &parts {
            self.invalidate(*r);
        }
        // Loading blocks wait for their next step too, and stand still while hidden.
        if animate || self.turn.is_some() || !parts.is_empty() || self.stage.glow_in().is_some() {
            self.request_frame(qh);
        }
        self.wl.commit();
        self.mapped = true;
        true
    }

    /// Starts the motion `plan` asks for: keeps the pixels on screen, where the last
    /// buffer still has them (also those of a motion that runs now), before the new
    /// picture is copied over them.
    fn begin_turn(&mut self, plan: motion::Plan, damage: &[IRect]) {
        let Some(front) = self.front.filter(|&i| self.bufs.get(i).is_some_and(|b| b.size == (self.dw, self.dh))) else { return };
        let mut plan = plan;
        let (s, dw, dh) = (self.s, self.dw, self.dh);
        let find = |plan: &motion::Plan| motion::Turn::area(plan, damage, s, dw, dh);
        let Some(mut area) = find(&plan) else { return };
        if !self.budget.allows(area.area()) {
            if plan.movers.is_empty() || !plan.veil {
                return;
            }
            plan.still = true;
            area = match find(&plan) {
                Some(a) if self.budget.allows(a.area()) => a,
                _ => return,
            };
        }
        if let Some(t) = &self.turn {
            // One that runs goes over to the new picture from where it is.
            area = area.union(t.area);
        }
        let ground = motion::Ground { back: &self.back, w: self.dw, h: self.dh, abgr: self.abgr };
        let map = &self.bufs[front].map;
        let keep = |area: IRect| {
            let row = area.w as usize * 4;
            let mut px = Vec::with_capacity(row * area.h as usize);
            for y in area.y..area.y + area.h {
                let o = (y as usize * dw as usize + area.x as usize) * 4;
                px.extend_from_slice(&map[o..o + row]);
            }
            px
        };
        if plan.page {
            // Most of a page often stays as it was.
            match motion::Turn::trim(area, map, &ground) {
                Some(small) => area = small,
                None => return,
            }
        }
        let before = keep(area);
        self.turn = Some(motion::Turn::new(plan, area, before, &ground, self.s, crate::anim::now()));
    }

    /// Paints the whole surface as well and says what differs from the back buffer.
    fn compare(&mut self, paint: &mut impl FnMut(&mut Canvas)) {
        let len = self.dw as usize * self.dh as usize * 4;
        let kept = self.back.clone();
        self.paint_area(IRect::full(self.dw, self.dh), paint);
        match crate::slide::differ(&kept[..len], &self.back[..len], self.dw) {
            Some((n, r, most)) => {
                eprintln!("lite-ui: moved frame differs in {n} pixels by up to {most}, {}x{}+{}+{}", r.w, r.h, r.x, r.y);
                crate::slide::keep(&kept[..len], &self.back[..len], (self.dw, self.dh));
            }
            None => eprintln!("lite-ui: moved frame is the same"),
        }
        self.back = kept;
    }

    fn paint_area(&mut self, d: IRect, paint: &mut impl FnMut(&mut Canvas)) {
        let (w, h, s) = (self.w, self.h, self.s);
        crate::canvas::set_paint_target(s, self.dw, self.dh);
        let dw = self.dw;
        let stride = dw as usize * 4;
        if d.x == 0 && d.w == dw {
            // Full rows are contiguous in the back buffer: paint in place.
            let rows = &mut self.back[d.y as usize * stride..(d.y + d.h) as usize * stride];
            rows.fill(0);
            if let Some(pm) = PixmapMut::from_bytes(rows, dw, d.h) {
                paint(&mut Canvas::scaled(pm, 0, d.y, w, h, s));
            }
            return;
        }
        let len = d.w as usize * d.h as usize * 4;
        if self.scratch.len() < len {
            self.scratch.resize(len, 0);
        }
        let area = &mut self.scratch[..len];
        area.fill(0);
        if let Some(pm) = PixmapMut::from_bytes(area, d.w, d.h) {
            paint(&mut Canvas::scaled(pm, d.x, d.y, w, h, s));
        }
        let row = d.w as usize * 4;
        for r in 0..d.h as usize {
            let dst = (d.y as usize + r) * stride + d.x as usize * 4;
            self.back[dst..dst + row].copy_from_slice(&self.scratch[r * row..(r + 1) * row]);
        }
    }

    fn free_buffer<D>(&mut self, shm: &WlShm, qh: &QueueHandle<D>) -> Option<usize>
    where
        D: Dispatch<WlBuffer, BufFlag> + Dispatch<WlShmPool, PoolData> + 'static,
    {
        // Of the free buffers, the one that misses least: after a full repaint
        // a buffer the compositor has already given back needs only the new
        // damage, where the first free one in order may need everything. One of
        // another size comes last: it needs a wl_buffer of this size.
        let size = (self.dw, self.dh);
        let free = self.bufs.iter().enumerate().filter(|(_, b)| !b.busy.0.load(Ordering::Acquire));
        let best = free.min_by_key(|(_, b)| if b.size == size { b.stale.iter().map(|a| a.area()).sum::<u64>() } else { u64::MAX }).map(|(i, _)| i);
        if let Some(i) = best {
            if self.bufs[i].size == size || self.refit(i, qh).is_some() {
                return Some(i);
            }
            self.bufs.swap_remove(i).destroy();
            self.front = None;
        }
        if self.bufs.len() >= MAX_BUFS {
            return None;
        }
        if self.bufs.is_empty() {
            // Formats arrive after wl_shm is bound: decide with the first buffer.
            self.abgr = zero_copy();
        }
        let bytes = self.dw as usize * self.dh as usize * 4;
        let fd = rustix::fs::memfd_create("lite-ui", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        let file = std::fs::File::from(fd);
        file.set_len(bytes as u64).ok()?;
        let map = unsafe { MmapMut::map_mut(&file) }.ok()?;
        let pool = shm.create_pool(file.as_fd(), bytes as i32, qh, PoolData);
        let (wl, busy) = self.wl_buffer(&pool, qh);
        self.bufs.push(Buf { wl, size, file, pool, map, busy, stale: vec![IRect::full(size.0, size.1)] });
        Some(self.bufs.len() - 1)
    }

    /// A wl_buffer of the surface's size at the start of `pool`.
    fn wl_buffer<D>(&self, pool: &WlShmPool, qh: &QueueHandle<D>) -> (WlBuffer, BufFlag)
    where
        D: Dispatch<WlBuffer, BufFlag> + 'static,
    {
        let format = if self.abgr { wl_shm::Format::Abgr8888 } else { wl_shm::Format::Argb8888 };
        let busy = BufFlag::default();
        (pool.create_buffer(0, self.dw as i32, self.dh as i32, self.dw as i32 * 4, format, qh, busy.clone()), busy)
    }

    /// Makes buffer `i`, which the compositor does not hold, one of the surface's
    /// size: in the memory it has, or more of it. `None` when it should be made anew
    /// (much too large now, or no memory).
    fn refit<D>(&mut self, i: usize, qh: &QueueHandle<D>) -> Option<()>
    where
        D: Dispatch<WlBuffer, BufFlag> + 'static,
    {
        let need = self.dw as usize * self.dh as usize * 4;
        let have = self.bufs[i].map.len();
        let hold = room(have, need);
        // A pool never shrinks.
        if hold < have || hold > i32::MAX as usize {
            return None;
        }
        if hold > have {
            let b = &mut self.bufs[i];
            b.file.set_len(hold as u64).ok()?;
            b.map = unsafe { MmapMut::map_mut(&b.file) }.ok()?;
            b.pool.resize(hold as i32);
        }
        let (wl, busy) = self.wl_buffer(&self.bufs[i].pool, qh);
        let size = (self.dw, self.dh);
        let b = &mut self.bufs[i];
        std::mem::replace(&mut b.wl, wl).destroy();
        (b.busy, b.size, b.stale) = (busy, size, vec![IRect::full(size.0, size.1)]);
        Some(())
    }

    /// Frees the buffers and the wl_surface (the caller destroys its role first).
    pub fn destroy(mut self) {
        if let Some((a, _)) = self.alpha.take() {
            a.destroy();
        }
        if let Some(vp) = self.viewport.take() {
            vp.destroy();
        }
        for b in self.bufs.drain(..) {
            b.destroy();
        }
        self.wl.destroy();
    }

    /// The current picture, premultiplied RGBA (for screenshots and tests).
    pub fn pixels(&self) -> &[u8] {
        &self.back[..self.dw as usize * self.dh as usize * 4]
    }
}

/// A logical length in device pixels.
fn dev_len(v: u32, s: f32) -> u32 {
    if s == 1.0 {
        v
    } else {
        (v as f32 * s).round() as u32
    }
}

/// Adds `d` to the damaged areas: merged with one it overlaps or nearly touches
/// (when the union costs no more than both apart), else kept apart. Past
/// [`MAX_AREAS`] the pair whose union grows least is merged.
fn add_area(list: &mut Vec<IRect>, d: IRect) {
    let mut d = d;
    // Merging can make the union swallow others: repeat until nothing merges.
    loop {
        let hit = list.iter().position(|o| {
            let u = o.union(d);
            u.area() <= o.area() + d.area()
        });
        match hit {
            Some(i) => d = list.swap_remove(i).union(d),
            None => break,
        }
    }
    list.push(d);
    while list.len() > MAX_AREAS {
        let mut best = (0, 1, u64::MAX);
        for i in 0..list.len() {
            for j in i + 1..list.len() {
                let grow = list[i].union(list[j]).area().saturating_sub(list[i].area() + list[j].area());
                if grow < best.2 {
                    best = (i, j, grow);
                }
            }
        }
        let b = list.swap_remove(best.1);
        list[best.0] = list[best.0].union(b);
    }
}

/// Copies area `a` of the RGBA back buffer into a wl_shm buffer.
fn upload(back: &[u8], map: &mut [u8], w: u32, a: IRect, abgr: bool) {
    let stride = w as usize * 4;
    let row = a.w as usize * 4;
    for y in a.y as usize..(a.y + a.h) as usize {
        let o = y * stride + a.x as usize * 4;
        let (src, dst) = (&back[o..o + row], &mut map[o..o + row]);
        if abgr {
            dst.copy_from_slice(src);
        } else {
            swizzle(src, dst);
        }
    }
}

/// RGBA to BGRA, four bytes at a time (the compiler vectorizes the loop).
#[inline]
pub fn swizzle(src: &[u8], dst: &mut [u8]) {
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let v = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
        let v = (v & 0xff00_ff00) | ((v >> 16) & 0xff) | ((v & 0xff) << 16);
        let d: &mut [u8; 4] = d.try_into().unwrap();
        *d = v.to_le_bytes();
    }
}

#[cfg(test)]
mod area_tests {
    use super::*;

    fn r(x: u32, y: u32, w: u32, h: u32) -> IRect {
        IRect { x, y, w, h }
    }

    #[test]
    fn apart_areas_stay_apart_and_overlaps_merge() {
        let mut l = Vec::new();
        add_area(&mut l, r(0, 0, 10, 10));
        add_area(&mut l, r(100, 100, 10, 10));
        assert_eq!(l.len(), 2);
        add_area(&mut l, r(5, 0, 10, 10));
        assert_eq!(l.len(), 2);
        assert!(l.contains(&r(0, 0, 15, 10)));
        // One that bridges both swallows them.
        add_area(&mut l, r(0, 0, 110, 110));
        assert_eq!(l, vec![r(0, 0, 110, 110)]);
    }

    #[test]
    fn too_many_areas_are_merged() {
        let mut l = Vec::new();
        for i in 0..20 {
            add_area(&mut l, r(i * 50, 0, 10, 10));
        }
        assert!(l.len() <= MAX_AREAS);
        let covered: u64 = l.iter().map(|a| a.area()).sum();
        assert!(covered >= 20 * 100);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_pulled_larger_asks_for_memory_now_and_then() {
        // From 800x600 to 1200x900 a pixel at a time, as a drag does.
        let (mut have, mut grown) = (0, 0);
        for k in 0..=400usize {
            let need = (800 + k) * (600 + k * 3 / 4) * 4;
            let hold = room(have, need);
            assert!(hold >= need);
            grown += (hold != have) as u32;
            have = hold;
        }
        assert!(grown <= 6, "{grown} times");
        // Back down it stays; far smaller it lets go.
        assert_eq!(room(have, 800 * 600 * 4), have);
        assert_eq!(room(have, 1000), 1000);
        assert_eq!(room(0, 1000), 1000);
    }

    #[test]
    fn swizzle_swaps_red_and_blue() {
        let src = [1u8, 2, 3, 4, 10, 20, 30, 40];
        let mut dst = [0u8; 8];
        swizzle(&src, &mut dst);
        assert_eq!(dst, [3, 2, 1, 4, 30, 20, 10, 40]);
    }

    #[test]
    fn cover_clips() {
        assert_eq!(IRect::cover((-5.0, 2.5, 10.0, 3.0), 100, 4), Some(IRect { x: 0, y: 2, w: 5, h: 2 }));
        assert_eq!(IRect::cover((200.0, 0.0, 5.0, 5.0), 100, 100), None);
    }
}
