//! Video on subsurfaces: the picture goes to the compositor on a surface of its
//! own, so a playing video never repaints the window, and the controls and
//! subtitles go on a second one above it, painted with lite-ui only when they
//! change.
//!
//! - [`VideoView::new`] makes both as subsurfaces of a window's surface, on a
//!   private event queue of the same connection (the app's runtime is not
//!   involved: nothing in `app.rs` knows about them). Both take no input (an
//!   empty input region), so the pointer goes on reaching the window below and
//!   the app hit-tests the controls in its own coordinates.
//! - The picture surface shows `wl_shm` XRGB8888 buffers (`bgr0` in ffmpeg's
//!   words: no conversion on the way) at the decoder's size; `wp_viewporter`
//!   scales them to the place given with [`VideoView::place`]. On a GPU
//!   compositor that scaling is free; on pixman it is one pass by the
//!   compositor, cheaper than scaling in the decoder and copying the result.
//! - The picture is desynchronised from the window: a frame is one commit of
//!   its own surface. A [`FrameTarget`] (`Send`) does it from the decoding
//!   thread: free buffers, the pixels to fill, `present`. It skips frames the
//!   compositor has not asked for yet (the window hidden, a slow compositor):
//!   the frame callback of the last one is still pending.
//! - The overlay is a lite-ui [`Surface`]: damage-tracked, painted with a
//!   [`Canvas`] like any window, unmapped when it holds nothing (no per-frame
//!   blending in the compositor while only the picture shows).
//!
//! Positions are logical pixels in the parent surface's coordinates (a
//! window's card starts at its margin: add [`crate::app::Cx::window_margin`]).
//! The subsurfaces' positions are the parent's state: they apply with the
//! window's next commit, so the app repaints (at least a pixel of) the window
//! after [`VideoView::place`].

use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use memmap2::MmapMut;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_client::protocol::wl_subsurface::WlSubsurface;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

use crate::canvas::Canvas;
use crate::geom::R;
use crate::surface::{PoolData, Surface};

/// The state of the private event queue (nothing to keep: the events only
/// set flags).
pub struct VideoState;

crate::delegate_ui!(VideoState);

macro_rules! no_events {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for VideoState {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}

no_events!(WlCompositor, WlSubcompositor, WlSubsurface, WlSurface, WlRegion, WpViewporter, WpViewport);

impl Dispatch<WlRegistry, GlobalListContents> for VideoState {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

/// Set while the picture's frame callback is pending (its own type, so the
/// overlay's animation clock is not fed by video frames).
#[derive(Clone, Default)]
pub struct Tick(Arc<AtomicBool>);

impl Dispatch<WlCallback, Tick> for VideoState {
    fn event(_: &mut Self, _: &WlCallback, event: wl_callback::Event, t: &Tick, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { .. } = event {
            t.0.store(false, Ordering::Release);
        }
    }
}

/// Set while the compositor holds a frame buffer.
#[derive(Clone, Default)]
pub struct FrameBusy(Arc<AtomicBool>);

impl Dispatch<WlBuffer, FrameBusy> for VideoState {
    fn event(_: &mut Self, _: &WlBuffer, event: wayland_client::protocol::wl_buffer::Event, b: &FrameBusy, _: &Connection, _: &QueueHandle<Self>) {
        if let wayland_client::protocol::wl_buffer::Event::Release = event {
            b.0.store(false, Ordering::Release);
        }
    }
}

type Queue = Arc<Mutex<EventQueue<VideoState>>>;

/// What the window and the decoding thread share about the picture surface.
struct Shown {
    /// Where the picture goes (parent coordinates), `None` while hidden.
    rect: Option<R>,
    /// The buffer on screen, kept to show again after a hide.
    attached: Option<WlBuffer>,
}

/// The overlay's number in the trace, away from the app's surfaces.
const OVERLAY: usize = 1000;

/// The picture and overlay subsurfaces of one window.
pub struct VideoView {
    conn: Connection,
    queue: Queue,
    qh: QueueHandle<VideoState>,
    shm: WlShm,
    video: WlSurface,
    video_sub: WlSubsurface,
    video_vp: WpViewport,
    shown: Arc<Mutex<Shown>>,
    tick: Tick,
    overlay: Surface,
    overlay_sub: WlSubsurface,
    overlay_at: Option<R>,
    /// The last `trace tree` this overlay answered ([`crate::trace`]).
    traced: u32,
    target_taken: bool,
}

/// Dispatches what was read for the private queue; reads the socket when
/// `wait` is given and nothing was pending (another thread may read too:
/// the guard makes that safe).
fn pump(conn: &Connection, queue: &Queue, wait: Option<Duration>) {
    let guard = {
        let Ok(mut q) = queue.lock() else { return };
        if q.dispatch_pending(&mut VideoState).unwrap_or(0) > 0 || wait.is_none() {
            let _ = q.flush();
            return;
        }
        let _ = q.flush();
        q.prepare_read()
    };
    let Some(guard) = guard else {
        if let Ok(mut q) = queue.lock() {
            let _ = q.dispatch_pending(&mut VideoState);
        }
        return;
    };
    let ms = wait.map_or(0, |d| d.as_millis().min(i32::MAX as u128) as i32);
    let fd = guard.connection_fd();
    let mut fds = [rustix::event::PollFd::new(&fd, rustix::event::PollFlags::IN)];
    let ready = rustix::event::poll(&mut fds, ms).unwrap_or(0) > 0;
    if ready {
        let _ = guard.read();
    } else {
        drop(guard);
    }
    if let Ok(mut q) = queue.lock() {
        let _ = q.dispatch_pending(&mut VideoState);
    }
    let _ = conn.flush();
}

impl VideoView {
    /// Makes the picture and overlay subsurfaces of `parent`, drawn at
    /// `scale` (the parent's: [`Surface::scale`]); `fractional` when the
    /// parent shows its buffer through a viewport. Fails without
    /// `wl_subcompositor` or `wp_viewporter`.
    pub fn new(parent: &WlSurface, scale: f32, fractional: bool) -> Result<VideoView, String> {
        let backend = parent.backend().upgrade().ok_or("no connection")?;
        let conn = Connection::from_backend(backend);
        let (globals, queue) = registry_queue_init::<VideoState>(&conn).map_err(|e| e.to_string())?;
        let qh = queue.handle();
        let compositor: WlCompositor = globals.bind(&qh, 4..=6, ()).map_err(|e| format!("wl_compositor: {e}"))?;
        let subcomp: WlSubcompositor = globals.bind(&qh, 1..=1, ()).map_err(|e| format!("wl_subcompositor: {e}"))?;
        let viewporter: WpViewporter = globals.bind(&qh, 1..=1, ()).map_err(|e| format!("wp_viewporter: {e}"))?;
        let shm: WlShm = globals.bind(&qh, 1..=1, ()).map_err(|e| format!("wl_shm: {e}"))?;
        let empty = compositor.create_region(&qh, ());

        let video = compositor.create_surface(&qh, ());
        let video_sub = subcomp.get_subsurface(&video, parent, &qh, ());
        video_sub.set_desync();
        video.set_input_region(Some(&empty));
        let video_vp = viewporter.get_viewport(&video, &qh, ());

        let over_wl = compositor.create_surface(&qh, ());
        let overlay_sub = subcomp.get_subsurface(&over_wl, parent, &qh, ());
        overlay_sub.set_desync();
        overlay_sub.place_above(&video);
        over_wl.set_input_region(Some(&empty));
        let mut overlay = Surface::new(over_wl);
        if fractional {
            overlay.set_viewport(viewporter.get_viewport(&overlay.wl, &qh, ()));
        }
        overlay.set_scale(scale);
        empty.destroy();
        video.commit();
        overlay.wl.commit();
        let _ = conn.flush();
        Ok(VideoView {
            conn,
            queue: Arc::new(Mutex::new(queue)),
            qh,
            shm,
            video,
            video_sub,
            video_vp,
            shown: Arc::new(Mutex::new(Shown { rect: None, attached: None })),
            tick: Tick::default(),
            overlay,
            overlay_sub,
            overlay_at: None,
            traced: 0,
            target_taken: false,
        })
    }

    /// The handle the decoding thread shows frames with (one per view).
    pub fn target(&mut self) -> Option<FrameTarget> {
        if self.target_taken {
            return None;
        }
        self.target_taken = true;
        Some(FrameTarget {
            conn: self.conn.clone(),
            queue: self.queue.clone(),
            qh: self.qh.clone(),
            shm: self.shm.clone(),
            wl: self.video.clone(),
            shown: self.shown.clone(),
            tick: self.tick.clone(),
            bufs: Vec::new(),
            size: (0, 0),
            last: None,
        })
    }

    /// Shows the picture at `r` (whole logical pixels, parent coordinates), or
    /// hides it. The position applies with the parent's next commit.
    pub fn place(&mut self, r: Option<R>) {
        let Ok(mut s) = self.shown.lock() else { return };
        let r = r.filter(|r| r.2 >= 1.0 && r.3 >= 1.0).map(|r| (r.0.round(), r.1.round(), r.2.round().max(1.0), r.3.round().max(1.0)));
        if r == s.rect {
            return;
        }
        match r {
            Some(r) => {
                self.video_sub.set_position(r.0 as i32, r.1 as i32);
                self.video_vp.set_destination(r.2 as i32, r.3 as i32);
                if s.rect.is_none() {
                    if let Some(b) = &s.attached {
                        self.video.attach(Some(b), 0, 0);
                        self.video.damage_buffer(0, 0, i32::MAX, i32::MAX);
                    }
                }
            }
            None => {
                self.video.attach(None, 0, 0);
            }
        }
        s.rect = r;
        self.video.commit();
        let _ = self.conn.flush();
    }

    /// Shows only the part `src` of the picture (its own pixels: x, y, width, height)
    /// in the place given with [`VideoView::place`]; the frames to come must hold it.
    /// Applies with the next frame.
    pub fn crop(&mut self, src: (f64, f64, f64, f64)) {
        self.video_vp.set_source(src.0, src.1, src.2, src.3);
    }

    /// Where the picture is, when shown.
    pub fn rect(&self) -> Option<R> {
        self.shown.lock().ok().and_then(|s| s.rect)
    }

    /// Drops the frame on screen (a new video starts on black, not on the
    /// last picture of the one before).
    pub fn clear(&mut self) {
        let Ok(mut s) = self.shown.lock() else { return };
        s.attached = None;
        self.video.attach(None, 0, 0);
        self.video.commit();
        let _ = self.conn.flush();
    }

    /// Sets where the overlay goes (parent coordinates) and its scale, or hides
    /// it. A new size repaints it whole with the next [`VideoView::draw_overlay`].
    pub fn place_overlay(&mut self, r: Option<R>, scale: f32) {
        let r = r.filter(|r| r.2 >= 1.0 && r.3 >= 1.0).map(|r| (r.0.round(), r.1.round(), r.2.round(), r.3.round()));
        self.overlay.set_scale(scale);
        match r {
            Some(r) => {
                if self.overlay_at.map(|o| (o.0, o.1)) != Some((r.0, r.1)) {
                    self.overlay_sub.set_position(r.0 as i32, r.1 as i32);
                }
                self.overlay.resize(r.2 as u32, r.3 as u32);
            }
            None => {
                if self.overlay.shown() {
                    self.overlay.unmap();
                    let _ = self.conn.flush();
                }
            }
        }
        self.overlay_at = r;
    }

    /// The overlay's place, when shown.
    pub fn overlay_rect(&self) -> Option<R> {
        self.overlay_at
    }

    /// Marks part of the overlay (its own coordinates) for repainting.
    pub fn mark_overlay(&mut self, r: R) {
        self.overlay.invalidate(r);
    }

    pub fn mark_overlay_all(&mut self) {
        self.overlay.invalidate_all();
    }

    /// Whether the overlay has damage left to paint (a draw that found no
    /// free buffer: try again on the next loop turn).
    pub fn overlay_dirty(&self) -> bool {
        self.overlay_at.is_some() && (self.overlay.dirty() || crate::trace::asked() != self.traced)
    }

    /// Paints the overlay's damage with `paint` (overlay coordinates, cleared
    /// to transparent first) and shows it. False when nothing was drawn.
    pub fn draw_overlay(&mut self, mut paint: impl FnMut(&mut Canvas)) -> bool {
        let Some(at) = self.overlay_at else { return false };
        pump(&self.conn, &self.queue, None);
        let asked = crate::trace::asked();
        let gather = asked != self.traced;
        if gather {
            self.overlay.invalidate_all();
        }
        let traced = &mut self.traced;
        let drawn = self.overlay.draw(&self.shm, &self.qh, false, |cv| {
            let c = cv.clip();
            let whole = c.0 <= 0.0 && c.1 <= 0.0 && c.2 >= cv.width() as f32 - 0.5 && c.3 >= cv.height() as f32 - 0.5;
            if gather && whole {
                crate::access::begin();
                cv.ask(true);
            }
            paint(cv);
            if gather && whole {
                cv.ask(false);
                let mut tree = crate::access::end();
                tree.name();
                crate::trace::tree(OVERLAY, (at.0, at.1), (cv.width() as f32, cv.height() as f32), &tree);
                *traced = asked;
            }
            if crate::trace::on() {
                crate::trace::painted(OVERLAY, cv.clip());
            }
        });
        if drawn {
            let _ = self.conn.flush();
        }
        drawn
    }

    /// Reads and handles what the compositor sent the subsurfaces (buffer
    /// releases): the decoding thread does it while it plays; call it before
    /// drawing when nothing plays.
    pub fn pump(&self) {
        pump(&self.conn, &self.queue, None);
    }
}

impl Drop for VideoView {
    fn drop(&mut self) {
        self.video_vp.destroy();
        self.video_sub.destroy();
        self.overlay_sub.destroy();
        // The surface itself goes with its subsurface role gone.
        let over = std::mem::replace(&mut self.overlay, Surface::new(self.video.clone()));
        over.destroy();
        self.video.destroy();
        let _ = self.conn.flush();
    }
}

struct FrameBuf {
    wl: WlBuffer,
    busy: FrameBusy,
    map: MmapMut,
}

/// Shows decoded frames on the picture surface, from any thread.
pub struct FrameTarget {
    conn: Connection,
    queue: Queue,
    qh: QueueHandle<VideoState>,
    shm: WlShm,
    wl: WlSurface,
    shown: Arc<Mutex<Shown>>,
    tick: Tick,
    bufs: Vec<FrameBuf>,
    size: (u32, u32),
    /// When the last frame went to the compositor.
    last: Option<Instant>,
}

// SAFETY: the mappings are plain memory owned by this value; every Wayland
// object in it is Send (wayland-client proxies are thread-safe).
unsafe impl Send for FrameTarget {}

/// A frame the compositor has not called back for is given up on after this
/// long (a compositor that never calls back for a hidden surface).
const TICK_TIMEOUT: Duration = Duration::from_millis(500);

impl FrameTarget {
    /// Makes `count` buffers of `w` x `h` pixels (the old ones are dropped).
    pub fn set_format(&mut self, w: u32, h: u32, count: usize) -> Result<(), String> {
        if (w, h) == self.size && self.bufs.len() == count {
            return Ok(());
        }
        self.release_all();
        let stride = w as usize * 4;
        let size = stride * h as usize;
        let total = size * count;
        let fd = rustix::fs::memfd_create("lite-video", rustix::fs::MemfdFlags::CLOEXEC).map_err(|e| e.to_string())?;
        let file = std::fs::File::from(fd);
        file.set_len(total as u64).map_err(|e| e.to_string())?;
        let pool = self.shm.create_pool(file.as_fd(), total as i32, &self.qh, PoolData);
        for i in 0..count {
            // One mapping per buffer, so each can be handed out as a slice.
            // SAFETY: the file is ours and sized above; no one else maps it
            // writable but the compositor, which only reads it.
            let map = unsafe { memmap2::MmapOptions::new().offset((i * size) as u64).len(size).map_mut(&file) }.map_err(|e| e.to_string())?;
            let busy = FrameBusy::default();
            let wl = pool.create_buffer((i * size) as i32, w as i32, h as i32, stride as i32, wl_shm::Format::Xrgb8888, &self.qh, busy.clone());
            self.bufs.push(FrameBuf { wl, busy, map });
        }
        pool.destroy();
        self.size = (w, h);
        let _ = self.conn.flush();
        Ok(())
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn count(&self) -> usize {
        self.bufs.len()
    }

    /// Whether the compositor still holds buffer `i`.
    pub fn busy(&self, i: usize) -> bool {
        self.bufs.get(i).is_some_and(|b| b.busy.0.load(Ordering::Acquire))
    }

    /// Handles what arrived; with `wait`, waits up to that long for events.
    pub fn pump(&self, wait: Option<Duration>) {
        pump(&self.conn, &self.queue, wait);
    }

    /// The pixels of buffer `i` (XRGB8888, rows of `w * 4` bytes).
    pub fn pixels(&mut self, i: usize) -> &mut [u8] {
        &mut self.bufs[i].map[..]
    }

    /// Whether a frame shown now would be seen: the last one's callback came
    /// (or is long overdue), and the picture is placed.
    pub fn wanted(&self) -> bool {
        let placed = self.shown.lock().ok().is_some_and(|s| s.rect.is_some());
        placed && (!self.tick.0.load(Ordering::Acquire) || self.last.map_or(true, |t| t.elapsed() > TICK_TIMEOUT))
    }

    /// Whether the compositor asked for a frame since the last one, however long ago
    /// that was: it does not for a surface that is covered or on a screen that is off.
    pub fn asked(&self) -> bool {
        !self.tick.0.load(Ordering::Acquire)
    }

    /// Shows buffer `i`. Returns false when it was not shown (hidden).
    pub fn present(&mut self, i: usize) -> bool {
        self.present_areas(i, &[(0, 0, self.size.0, self.size.1)])
    }

    /// The same for a frame that differs from the one on screen only in `areas` (x, y,
    /// width, height in its own pixels): the compositor redraws no more than those.
    pub fn present_areas(&mut self, i: usize, areas: &[(u32, u32, u32, u32)]) -> bool {
        let Some(b) = self.bufs.get(i) else { return false };
        let Ok(mut s) = self.shown.lock() else { return false };
        s.attached = Some(b.wl.clone());
        if s.rect.is_none() {
            return false;
        }
        b.busy.0.store(true, Ordering::Release);
        self.wl.attach(Some(&b.wl), 0, 0);
        for a in areas {
            self.wl.damage_buffer(a.0 as i32, a.1 as i32, a.2 as i32, a.3 as i32);
        }
        self.tick.0.store(true, Ordering::Release);
        self.wl.frame(&self.qh, self.tick.clone());
        self.wl.commit();
        drop(s);
        self.last = Some(Instant::now());
        let _ = self.conn.flush();
        true
    }

    fn release_all(&mut self) {
        if let Ok(mut s) = self.shown.lock() {
            if s.attached.is_some() {
                s.attached = None;
                self.wl.attach(None, 0, 0);
                self.wl.commit();
            }
        }
        for b in self.bufs.drain(..) {
            b.wl.destroy();
        }
        self.size = (0, 0);
    }
}

impl Drop for FrameTarget {
    fn drop(&mut self) {
        self.release_all();
        let _ = self.conn.flush();
    }
}

/// Fits a `w` x `h` picture inside `r`, centred, keeping its shape (the
/// letterbox), on whole pixels.
pub fn fit(r: R, w: u32, h: u32) -> R {
    if w == 0 || h == 0 || r.2 <= 0.0 || r.3 <= 0.0 {
        return r;
    }
    let s = (r.2 / w as f32).min(r.3 / h as f32);
    let (fw, fh) = ((w as f32 * s).round(), (h as f32 * s).round());
    ((r.0 + (r.2 - fw) / 2.0).round(), (r.1 + (r.3 - fh) / 2.0).round(), fw, fh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_letterboxes_and_pillarboxes() {
        assert_eq!(fit((0.0, 0.0, 1000.0, 1000.0), 1920, 1080), (0.0, 219.0, 1000.0, 563.0));
        assert_eq!(fit((10.0, 0.0, 1000.0, 400.0), 640, 480), (244.0, 0.0, 533.0, 400.0));
        assert_eq!(fit((0.0, 0.0, 854.0, 480.0), 854, 480), (0.0, 0.0, 854.0, 480.0));
    }
}
