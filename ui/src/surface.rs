//! wl_shm surfaces drawn on the CPU.
//!
//! A [`Surface`] keeps the whole picture in a back buffer and repaints only the
//! damaged area. Each wl_buffer remembers which area it misses since it was last
//! shown, so a frame copies just that area (the damage of this frame and of the
//! frames that buffer skipped). When the compositor takes RGBA (`ABGR8888`), the copy
//! is a plain memcpy of rows; otherwise each pixel's red and blue are swapped.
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

use crate::canvas::Canvas;
use crate::geom::{IRect, R};

/// Receives the events lite-ui handles; see [`crate::delegate_ui!`].
pub struct Ui;

/// Set while the compositor holds a buffer.
#[derive(Clone, Default)]
pub struct BufFlag(Arc<AtomicBool>);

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
        if let wl_callback::Event::Done { .. } = event {
            flag.0.store(false, Ordering::Release);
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
    map: MmapMut,
    busy: BufFlag,
    /// Area that changed since this buffer was last filled.
    stale: Vec<IRect>,
}

/// The most buffers a surface uses; with three, a frame never waits on the compositor.
const MAX_BUFS: usize = 3;
/// The most separate damaged areas a frame paints; more are merged (the pair that
/// grows least first). Painting two small cards costs less than their bounding box.
const MAX_AREAS: usize = 8;

pub struct Surface {
    pub wl: WlSurface,
    w: u32,
    h: u32,
    back: Vec<u8>,
    scratch: Vec<u8>,
    bufs: Vec<Buf>,
    damage: Vec<IRect>,
    frame: FrameFlag,
    abgr: bool,
    alpha: Option<(AlphaSurface, u32)>,
    mapped: bool,
}

impl Surface {
    pub fn new(wl: WlSurface) -> Surface {
        Surface { wl, w: 0, h: 0, back: Vec::new(), scratch: Vec::new(), bufs: Vec::new(), damage: Vec::new(), frame: FrameFlag::default(), abgr: zero_copy(), alpha: None, mapped: false }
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

    /// Sets the size from a configure. Returns whether it changed (then all of it
    /// is repainted).
    pub fn resize(&mut self, w: u32, h: u32) -> bool {
        if (w, h) == (self.w, self.h) {
            return false;
        }
        for b in self.bufs.drain(..) {
            b.wl.destroy();
        }
        self.w = w;
        self.h = h;
        self.back = vec![0; (w as usize) * (h as usize) * 4];
        self.damage.clear();
        self.invalidate_all();
        true
    }

    /// Marks `r` (surface pixels) for repainting.
    pub fn invalidate(&mut self, r: R) {
        if let Some(d) = IRect::cover(r, self.w, self.h) {
            add_area(&mut self.damage, d);
        }
    }

    pub fn invalidate_all(&mut self) {
        if self.w > 0 && self.h > 0 {
            self.damage.clear();
            self.damage.push(IRect::full(self.w, self.h));
        }
    }

    /// Whether something waits to be painted.
    pub fn dirty(&self) -> bool {
        !self.damage.is_empty()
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
    }

    /// Whether the last frame callback has not come back yet.
    pub fn frame_pending(&self) -> bool {
        self.frame.0.load(Ordering::Acquire)
    }

    /// Whether `draw` would paint now.
    pub fn ready(&self) -> bool {
        !self.damage.is_empty() && self.w > 0 && !self.frame_pending()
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
        let w = self.w;
        let Some(idx) = self.free_buffer(shm, qh) else { return false };
        let t0 = trace().then(std::time::Instant::now);
        let mut areas = std::mem::take(&mut self.damage);
        // A wide area costs less painted as full rows: no scratch copy.
        for d in &mut areas {
            if d.w * 10 >= w * 6 {
                *d = IRect { x: 0, w, ..*d };
            }
        }
        // Widening may make areas overlap: merge them again.
        let mut merged = Vec::with_capacity(areas.len());
        for d in areas.drain(..) {
            add_area(&mut merged, d);
        }
        for d in &merged {
            self.paint_area(*d, &mut paint);
        }
        for b in &mut self.bufs {
            for d in &merged {
                add_area(&mut b.stale, *d);
            }
        }
        let t1 = t0.map(|_| std::time::Instant::now());
        let abgr = self.abgr;
        let b = &mut self.bufs[idx];
        let mut copied = 0;
        for s in b.stale.drain(..) {
            upload(&self.back, &mut b.map, w, s, abgr);
            copied += s.area();
        }
        if let (Some(t0), Some(t1)) = (t0, t1) {
            let c = copied;
            let list: Vec<String> = merged.iter().map(|d| format!("{}x{}+{}+{}", d.w, d.h, d.x, d.y)).collect();
            eprintln!(
                "lite-ui: {} paint {:.2} ms, upload {} px {:.2} ms ({})",
                list.join(","),
                (t1 - t0).as_secs_f64() * 1e3,
                c,
                t1.elapsed().as_secs_f64() * 1e3,
                if abgr { "rgba" } else { "swizzle" }
            );
        }
        b.busy.0.store(true, Ordering::Release);
        self.wl.attach(Some(&b.wl), 0, 0);
        for d in &merged {
            self.wl.damage_buffer(d.x as i32, d.y as i32, d.w as i32, d.h as i32);
        }
        self.damage = areas;
        if animate {
            self.request_frame(qh);
        }
        self.wl.commit();
        self.mapped = true;
        true
    }

    fn paint_area(&mut self, d: IRect, paint: &mut impl FnMut(&mut Canvas)) {
        let (w, h) = (self.w, self.h);
        let stride = w as usize * 4;
        if d.x == 0 && d.w == w {
            // Full rows are contiguous in the back buffer: paint in place.
            let rows = &mut self.back[d.y as usize * stride..(d.y + d.h) as usize * stride];
            rows.fill(0);
            if let Some(pm) = PixmapMut::from_bytes(rows, w, d.h) {
                paint(&mut Canvas::new(pm, 0, d.y, w, h));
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
            paint(&mut Canvas::new(pm, d.x, d.y, w, h));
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
        if let Some(i) = self.bufs.iter().position(|b| !b.busy.0.load(Ordering::Acquire)) {
            return Some(i);
        }
        if self.bufs.len() >= MAX_BUFS {
            return None;
        }
        if self.bufs.is_empty() {
            // Formats arrive after wl_shm is bound: decide with the first buffer.
            self.abgr = zero_copy();
        }
        let (w, h) = (self.w, self.h);
        let stride = w * 4;
        let size = stride as u64 * h as u64;
        let fd = rustix::fs::memfd_create("lite-ui", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        let file = std::fs::File::from(fd);
        file.set_len(size).ok()?;
        let map = unsafe { MmapMut::map_mut(&file) }.ok()?;
        let pool = shm.create_pool(file.as_fd(), size as i32, qh, PoolData);
        let format = if self.abgr { wl_shm::Format::Abgr8888 } else { wl_shm::Format::Argb8888 };
        let busy = BufFlag::default();
        let wl = pool.create_buffer(0, w as i32, h as i32, stride as i32, format, qh, busy.clone());
        pool.destroy();
        self.bufs.push(Buf { wl, map, busy, stale: vec![IRect::full(w, h)] });
        Some(self.bufs.len() - 1)
    }

    /// Frees the buffers and the wl_surface (the caller destroys its role first).
    pub fn destroy(mut self) {
        if let Some((a, _)) = self.alpha.take() {
            a.destroy();
        }
        for b in self.bufs.drain(..) {
            b.wl.destroy();
        }
        self.wl.destroy();
    }

    /// The current picture, premultiplied RGBA (for screenshots and tests).
    pub fn pixels(&self) -> &[u8] {
        &self.back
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
        d.copy_from_slice(&v.to_le_bytes());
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
