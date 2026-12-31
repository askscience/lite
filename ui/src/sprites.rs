//! Pictures that the compositor moves, scales and fades: subsurfaces of a surface of
//! the app, each showing one picture in shared memory.
//!
//! A [`Stage`] belongs to one parent surface; a [`Sprite`] is a place on it, a
//! [`Picture`] the pixels. What is set on sprites takes effect all at once with the
//! parent's next commit, so a frame of an animation is a few numbers for each sprite
//! and one commit, and nothing is painted. On a compositor with a GPU that is as good
//! as free at any size; one that composes on the processor (pixman) scales every
//! picture again for each frame, and is better served by pictures painted at their
//! size on the app's own surface ([`Picture::pixmap`]).
//!
//! ```ignore
//! let stage = Stage::new(&parent)?;                     // None: draw it yourself
//! let mut p = stage.picture(400, 300)?;
//! p.paint((200, 150), 2.0, |cv| ...);                   // or p.data_mut()
//! let mut s = stage.sprite()?;                          // over the parent
//! s.show(&p);
//! s.place((40.0, 40.0, 200.0, 150.0));
//! s.fade(0.5);
//! if s.commit() { win.ui.commit_frame(&cx.qh) }         // the parent's commit
//! ```
//!
//! Sprites take no input: the pointer goes on reaching the parent. Positions are
//! logical pixels of the parent, rounded to whole ones (edges together, so a picture
//! never shakes against its neighbour); a sprite may reach past the parent's edges.

use std::os::fd::AsFd;
use std::sync::atomic::Ordering;

use memmap2::MmapMut;
use resvg::tiny_skia::{Pixmap, PixmapMut, PixmapRef};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_buffer::WlBuffer;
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
use crate::surface::{AlphaManager, AlphaSurface, BufFlag, PoolData};

/// The state of a stage's event queue (nothing to keep: events only set flags).
pub struct StageState;

crate::delegate_ui!(StageState);

macro_rules! no_events {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for StageState {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}

no_events!(WlCompositor, WlSubcompositor, WlSubsurface, WlSurface, WlRegion, WpViewporter, WpViewport);

impl Dispatch<WlRegistry, GlobalListContents> for StageState {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

/// What sprites need besides shared memory.
struct Movers {
    compositor: WlCompositor,
    subcompositor: WlSubcompositor,
    viewporter: WpViewporter,
    alpha: AlphaManager,
}

/// Where sprites play: over and under one parent surface.
pub struct Stage {
    queue: EventQueue<StageState>,
    qh: QueueHandle<StageState>,
    shm: WlShm,
    parent: WlSurface,
    movers: Option<Movers>,
}

impl Stage {
    /// A stage on `parent`, on a queue of its own of the same connection. `None`
    /// without a connection or shared memory.
    pub fn new(parent: &WlSurface) -> Option<Stage> {
        let conn = Connection::from_backend(parent.backend().upgrade()?);
        let (globals, queue) = registry_queue_init::<StageState>(&conn).ok()?;
        let qh = queue.handle();
        let shm = globals.bind(&qh, 1..=1, ()).ok()?;
        let movers = (|| Some(Movers { compositor: globals.bind(&qh, 4..=6, ()).ok()?, subcompositor: globals.bind(&qh, 1..=1, ()).ok()?, viewporter: globals.bind(&qh, 1..=1, ()).ok()?, alpha: globals.bind(&qh, 1..=1, ()).ok()? }))();
        Some(Stage { queue, qh, shm, parent: parent.clone(), movers })
    }

    /// Whether the compositor can move, scale and fade ([`Stage::sprite`]), and takes
    /// the pictures as they are.
    pub fn moves(&self) -> bool {
        self.movers.is_some() && crate::surface::zero_copy()
    }

    /// Handles what came for the stage (call it once per loop turn).
    pub fn pump(&mut self) {
        let _ = self.queue.dispatch_pending(&mut StageState);
    }

    /// A picture of `w`×`h` pixels, clear.
    pub fn picture(&self, w: u32, h: u32) -> Option<Picture> {
        self.picture_as(w, h, wl_shm::Format::Abgr8888)
    }

    /// The same with the pixels in another order (four bytes each), for a capture that
    /// only writes that.
    pub fn picture_as(&self, w: u32, h: u32, format: wl_shm::Format) -> Option<Picture> {
        let bytes = w as usize * h as usize * 4;
        if bytes == 0 || bytes > i32::MAX as usize {
            return None;
        }
        let file = std::fs::File::from(rustix::fs::memfd_create("lite-picture", rustix::fs::MemfdFlags::CLOEXEC).ok()?);
        file.set_len(bytes as u64).ok()?;
        // SAFETY: the file is ours; the compositor writes it only while a capture was
        // asked for, and nobody reads it then.
        let map = unsafe { MmapMut::map_mut(&file) }.ok()?;
        let pool = self.shm.create_pool(file.as_fd(), bytes as i32, &self.qh, PoolData);
        let busy = BufFlag::default();
        let wl = pool.create_buffer(0, w as i32, h as i32, w as i32 * 4, format, &self.qh, busy.clone());
        pool.destroy();
        Some(Picture { wl, map, w, h, busy })
    }

    /// A new sprite above the parent and every sprite made before. `None` where the
    /// compositor cannot ([`Stage::moves`]).
    pub fn sprite(&self) -> Option<Sprite> {
        let m = self.movers.as_ref()?;
        let wl = m.compositor.create_surface(&self.qh, ());
        let sub = m.subcompositor.get_subsurface(&wl, &self.parent, &self.qh, ());
        sub.set_sync();
        let none = m.compositor.create_region(&self.qh, ());
        wl.set_input_region(Some(&none));
        none.destroy();
        let vp = m.viewporter.get_viewport(&wl, &self.qh, ());
        let alpha = m.alpha.get_surface(&wl, &self.qh, ());
        Some(Sprite { wl, sub, vp, alpha, at: (0, 0), size: (0, 0), opacity: u32::MAX, shown: false, changed: false })
    }
}

/// Pixels in shared memory, premultiplied RGBA, packed.
pub struct Picture {
    wl: WlBuffer,
    map: MmapMut,
    w: u32,
    h: u32,
    busy: BufFlag,
}

impl Picture {
    pub fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    /// The compositor may still read it: write into another one.
    pub fn busy(&self) -> bool {
        self.busy.0.load(Ordering::Acquire)
    }

    pub fn data(&self) -> &[u8] {
        &self.map
    }

    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.map
    }

    /// For a capture protocol that fills it.
    pub fn buffer(&self) -> &WlBuffer {
        &self.wl
    }

    pub fn pixmap(&self) -> Option<PixmapRef<'_>> {
        PixmapRef::from_bytes(&self.map, self.w, self.h)
    }

    /// Copies `p`, which has the same size.
    pub fn copy(&mut self, p: &Pixmap) {
        if (p.width(), p.height()) == (self.w, self.h) {
            self.map.copy_from_slice(p.data());
        }
    }

    /// Paints it anew: `logical` is the size `draw` works with, `scale` the device
    /// pixels per logical one.
    pub fn paint(&mut self, logical: (u32, u32), scale: f32, draw: impl FnOnce(&mut Canvas)) {
        self.map.fill(0);
        if let Some(pm) = PixmapMut::from_bytes(&mut self.map, self.w, self.h) {
            draw(&mut Canvas::scaled(pm, 0, 0, logical.0, logical.1, scale));
        }
    }

    /// Cuts the corners round, by `r` pixels of the picture.
    pub fn round(&mut self, r: f32) {
        let (w, h) = (self.w, self.h);
        crate::canvas::round_corners_at(&mut self.map, w, 0, 0, w, h, r);
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        self.wl.destroy();
    }
}

/// A picture somewhere on the stage. What is set on it shows with the parent's next
/// commit after [`Sprite::commit`].
pub struct Sprite {
    wl: WlSurface,
    sub: WlSubsurface,
    vp: WpViewport,
    alpha: AlphaSurface,
    at: (i32, i32),
    size: (i32, i32),
    opacity: u32,
    shown: bool,
    changed: bool,
}

/// The whole pixels of `r`: its edges rounded, at least one pixel large.
fn whole(r: R) -> ((i32, i32), (i32, i32)) {
    let (x0, y0) = (r.0.round() as i32, r.1.round() as i32);
    let (x1, y1) = ((r.0 + r.2).round() as i32, (r.1 + r.3).round() as i32);
    ((x0, y0), ((x1 - x0).max(1), (y1 - y0).max(1)))
}

impl Sprite {
    /// Shows `p` from now on (stretched to the place).
    pub fn show(&mut self, p: &Picture) {
        p.busy.0.store(true, Ordering::Release);
        self.wl.attach(Some(&p.wl), 0, 0);
        self.wl.damage_buffer(0, 0, i32::MAX, i32::MAX);
        self.shown = true;
        self.changed = true;
    }

    /// Puts it at `r` of the parent.
    pub fn place(&mut self, r: R) {
        let (at, size) = whole(r);
        if at != self.at {
            self.sub.set_position(at.0, at.1);
            self.at = at;
            self.changed = true;
        }
        if size != self.size {
            self.vp.set_destination(size.0, size.1);
            self.size = size;
            self.changed = true;
        }
    }

    /// How much of it shows, 0 to 1.
    pub fn fade(&mut self, a: f32) {
        let v = (a.clamp(0.0, 1.0) as f64 * u32::MAX as f64).round() as u32;
        if v != self.opacity {
            self.alpha.set_multiplier(v);
            self.opacity = v;
            self.changed = true;
        }
    }

    pub fn hide(&mut self) {
        if self.shown {
            self.wl.attach(None, 0, 0);
            self.shown = false;
            self.changed = true;
        }
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    /// Right above `o`.
    pub fn above(&mut self, o: &Sprite) {
        self.sub.place_above(&o.wl);
        self.changed = true;
    }

    /// Right under `o`.
    pub fn below(&mut self, o: &Sprite) {
        self.sub.place_below(&o.wl);
        self.changed = true;
    }

    /// Right under another surface of the same parent (a [`crate::gpu::Layer`]'s).
    pub fn under(&mut self, o: &WlSurface) {
        self.sub.place_below(o);
        self.changed = true;
    }

    /// Right under the parent surface itself.
    pub fn below_parent(&mut self, stage: &Stage) {
        self.sub.place_below(&stage.parent);
        self.changed = true;
    }

    /// Hands what was set to the compositor, which waits for the parent's commit.
    /// False when nothing changed (then the parent needs none for it).
    pub fn commit(&mut self) -> bool {
        if self.changed {
            self.wl.commit();
        }
        std::mem::take(&mut self.changed)
    }
}

impl Drop for Sprite {
    fn drop(&mut self) {
        self.alpha.destroy();
        self.vp.destroy();
        self.sub.destroy();
        self.wl.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_are_rounded_together() {
        // Two pictures side by side keep touching wherever they are.
        for i in 0..40 {
            let x = i as f32 * 0.13;
            let (a, b) = (whole((x, 0.0, 10.4, 5.0)), whole((x + 10.4, 0.0, 7.3, 5.0)));
            assert_eq!(a.0 .0 + a.1 .0, b.0 .0, "{x}");
        }
        assert_eq!(whole((3.0, 3.0, 0.2, 0.0)).1, (1, 1));
        assert_eq!(whole((-5.5, -30.0, 100.0, 50.0)), ((-6, -30), (101, 50)));
    }
}
