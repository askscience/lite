//! Pictures of windows where the compositor cannot take a single one ([`crate::live`]
//! is the better way): from one copy of each output (wlr-screencopy), so only of
//! windows that are whole on the screen. The copy is made small at once, window by
//! window, straight from the compositor's buffer; the full-size picture is never kept.
//!
//! [`Kept`] holds the last picture of each window, taken when it was last on the
//! screen: small, few, in memory only.

use std::os::fd::AsFd;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use lite_ui::tiny_skia::Pixmap;
use lite_ui::wayland_client::globals::{registry_queue_init, GlobalListContents};
use lite_ui::wayland_client::protocol::{wl_buffer::WlBuffer, wl_output::WlOutput, wl_registry::WlRegistry, wl_shm, wl_shm_pool::WlShmPool};
use lite_ui::wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use lite_ui::wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1::ZxdgOutputManagerV1, zxdg_output_v1};
use lite_ui::wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self as frame, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

/// A window wanted: where it is on the layout (logical) and the size of its picture.
pub struct Want {
    pub id: i64,
    pub rect: (i32, i32, i32, i32),
    pub size: (u32, u32),
}

/// The whole of it may not hold the overview up longer than this.
const LIMIT: Duration = Duration::from_millis(400);

#[derive(Default)]
struct State {
    /// Each output's place on the layout, logical.
    places: Vec<(i32, i32, i32, i32)>,
    offer: Option<(wl_shm::Format, u32, u32, u32)>,
    flipped: bool,
    done: Option<bool>,
}

macro_rules! ignore {
    ($($t:ty: $d:ty),*) => {$(
        impl Dispatch<$t, $d> for State {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &$d, _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}
ignore!(WlRegistry: GlobalListContents, WlOutput: (), wl_shm::WlShm: (), WlShmPool: (), WlBuffer: (), ZxdgOutputManagerV1: (), ZwlrScreencopyManagerV1: ());

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for State {
    fn event(st: &mut Self, _: &zxdg_output_v1::ZxdgOutputV1, ev: zxdg_output_v1::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            zxdg_output_v1::Event::LogicalPosition { x, y } => (st.places[*i].0, st.places[*i].1) = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => (st.places[*i].2, st.places[*i].3) = (width, height),
            _ => {}
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for State {
    fn event(st: &mut Self, _: &ZwlrScreencopyFrameV1, ev: frame::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            frame::Event::Buffer { format: WEnum::Value(f), width, height, stride } => st.offer = Some((f, width, height, stride)),
            frame::Event::Flags { flags: WEnum::Value(f) } => st.flipped = f.contains(frame::Flags::YInvert),
            frame::Event::Ready { .. } => st.done = Some(true),
            frame::Event::Failed => st.done = Some(false),
            _ => {}
        }
    }
}

/// Handles events until `ok`, at most until `end`.
fn wait(conn: &Connection, q: &mut EventQueue<State>, st: &mut State, end: Instant, ok: impl Fn(&State) -> bool) -> Option<()> {
    loop {
        q.dispatch_pending(st).ok()?;
        if ok(st) {
            return Some(());
        }
        conn.flush().ok()?;
        let Some(g) = q.prepare_read() else { continue };
        let left = end.checked_duration_since(Instant::now())?.as_millis() as i32 + 1;
        let ready = {
            let fd = g.connection_fd();
            let mut p = [rustix::event::PollFd::new(&fd, rustix::event::PollFlags::IN)];
            rustix::event::poll(&mut p, left).ok()? > 0
        };
        if !ready {
            return None;
        }
        g.read().ok()?;
    }
}

/// What comes from [`windows`].
pub enum Got {
    /// The screens are copied: whatever is shown on them now is in no picture.
    Copied,
    Picture(i64, Pixmap),
}

/// The pictures of `wants` that an output shows now, taken and made small on a thread.
pub fn windows(wants: Vec<Want>) -> Receiver<Got> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = take(&wants, &tx);
    });
    rx
}

/// An output's picture as the compositor wrote it.
struct Copy {
    map: memmap2::Mmap,
    size: (u32, u32, u32),
    flipped: bool,
    swap: bool,
    /// The output's place on the layout.
    place: (i32, i32, i32, i32),
}

fn take(wants: &[Want], out: &Sender<Got>) -> Option<()> {
    let end = Instant::now() + LIMIT;
    let conn = Connection::connect_to_env().ok()?;
    let (globals, mut q) = registry_queue_init::<State>(&conn).ok()?;
    let qh = q.handle();
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).ok()?;
    let mgr: ZwlrScreencopyManagerV1 = globals.bind(&qh, 1..=3, ()).ok()?;
    let xdg: ZxdgOutputManagerV1 = globals.bind(&qh, 2..=3, ()).ok()?;
    let names: Vec<u32> = globals.contents().with_list(|l| l.iter().filter(|g| g.interface == WlOutput::interface().name).map(|g| g.name).collect());
    let mut st = State { places: vec![(0, 0, 0, 0); names.len()], ..State::default() };
    let outputs: Vec<WlOutput> = names.iter().map(|n| globals.registry().bind(*n, 1, &qh, ())).collect();
    for (i, o) in outputs.iter().enumerate() {
        xdg.get_xdg_output(o, &qh, i);
    }
    q.roundtrip(&mut st).ok()?;
    let mut copies = Vec::new();
    for (i, o) in outputs.iter().enumerate() {
        if !wants.iter().any(|w| on(w, st.places[i])) {
            continue;
        }
        (st.offer, st.done, st.flipped) = (None, None, false);
        let f = mgr.capture_output(0, o, &qh, ());
        wait(&conn, &mut q, &mut st, end, |s| s.offer.is_some() || s.done.is_some())?;
        let Some((format, w, h, stride)) = st.offer else { continue };
        // Bytes in memory: BGRx for the first two, RGBx for the others.
        let swap = match format {
            wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888 => true,
            wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888 => false,
            _ => {
                f.destroy();
                continue;
            }
        };
        let len = stride as usize * h as usize;
        let file = std::fs::File::from(rustix::fs::memfd_create("lite-overview", rustix::fs::MemfdFlags::CLOEXEC).ok()?);
        file.set_len(len as u64).ok()?;
        let pool = shm.create_pool(file.as_fd(), len as i32, &qh, ());
        let buf = pool.create_buffer(0, w as i32, h as i32, stride as i32, format, &qh, ());
        pool.destroy();
        f.copy(&buf);
        let copied = wait(&conn, &mut q, &mut st, end, |s| s.done.is_some());
        f.destroy();
        buf.destroy();
        copied?;
        if st.done != Some(true) {
            continue;
        }
        // SAFETY: our own file, whole, and nobody writes it any more.
        let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
        copies.push(Copy { map, size: (w, h, stride), flipped: st.flipped, swap, place: st.places[i] });
    }
    out.send(Got::Copied).ok()?;
    for c in copies {
        let (ox, oy, ow, _) = c.place;
        let k = c.size.0 as f32 / ow.max(1) as f32;
        for want in wants.iter().filter(|w| on(w, c.place)) {
            let at = ((want.rect.0 - ox) as f32 * k, (want.rect.1 - oy) as f32 * k, want.rect.2 as f32 * k, want.rect.3 as f32 * k);
            if let Some(p) = shrink(&c.map, c.size, c.flipped, c.swap, true, at, want.size) {
                out.send(Got::Picture(want.id, p)).ok()?;
            }
        }
    }
    Some(())
}

/// Whether the whole window is on the output at `o` (a part would be drawn stretched).
fn on(w: &Want, o: (i32, i32, i32, i32)) -> bool {
    let r = w.rect;
    r.2 > 0 && r.3 > 0 && r.0 >= o.0 && r.1 >= o.1 && r.0 + r.2 <= o.0 + o.2 && r.1 + r.3 <= o.1 + o.3
}

/// The part `at` of a picture, made `size` small: each pixel the mean of up to 3x3
/// samples spread over what it stands for. `swap`: red and blue stand the other way
/// round; `solid`: the fourth byte says nothing.
#[allow(clippy::too_many_arguments)]
pub fn shrink(src: &[u8], (w, h, stride): (u32, u32, u32), flipped: bool, swap: bool, solid: bool, at: (f32, f32, f32, f32), size: (u32, u32)) -> Option<Pixmap> {
    let mut pm = Pixmap::new(size.0.max(1), size.1.max(1))?;
    let (kx, ky) = (at.2 / size.0.max(1) as f32, at.3 / size.1.max(1) as f32);
    let n = (kx.max(ky).round() as u32).clamp(1, 3);
    let row = pm.width() as usize * 4;
    let cols: Vec<usize> = (0..pm.width() * n).map(|i| ((at.0 + (i as f32 + 0.5) * kx / n as f32) as u32).min(w - 1) as usize * 4).collect();
    let total = n * n;
    let mut sum = vec![[0u32; 4]; pm.width() as usize];
    for (y, line) in pm.data_mut().chunks_exact_mut(row).enumerate() {
        sum.fill([0; 4]);
        for j in 0..n {
            let sy = ((at.1 + ((y as u32 * n + j) as f32 + 0.5) * ky / n as f32) as u32).min(h - 1);
            let sy = if flipped { h - 1 - sy } else { sy };
            let from = &src[sy as usize * stride as usize..][..w as usize * 4];
            for (s, c) in sum.iter_mut().zip(cols.chunks_exact(n as usize)) {
                for &x in c {
                    let p = &from[x..x + 4];
                    s[0] += p[0] as u32;
                    s[1] += p[1] as u32;
                    s[2] += p[2] as u32;
                    s[3] += p[3] as u32;
                }
            }
        }
        for (d, s) in line.chunks_exact_mut(4).zip(&sum) {
            let v = s.map(|v| (v / total) as u8);
            let a = if solid { 255 } else { v[3] };
            d.copy_from_slice(&if swap { [v[2], v[1], v[0], a] } else { [v[0], v[1], v[2], a] });
        }
    }
    Some(pm)
}

/// The last pictures of windows, the oldest first.
pub struct Kept {
    list: Vec<(i64, Pixmap)>,
    /// Bytes they may take together.
    pub limit: usize,
}

impl Kept {
    pub fn new(limit: usize) -> Kept {
        Kept { list: Vec::new(), limit }
    }

    pub fn get(&self, id: i64) -> Option<&Pixmap> {
        self.list.iter().find(|p| p.0 == id).map(|p| &p.1)
    }

    pub fn put(&mut self, id: i64, p: Pixmap) {
        self.list.retain(|x| x.0 != id);
        self.list.push((id, p));
        let mut bytes: usize = self.list.iter().map(|p| p.1.data().len()).sum();
        while bytes > self.limit && self.list.len() > 1 {
            bytes -= self.list.remove(0).1.data().len();
        }
    }

    /// Forgets the windows that are gone.
    pub fn retain(&mut self, there: impl Fn(i64) -> bool) {
        self.list.retain(|p| there(p.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_pictures_go_first() {
        let p = || Pixmap::new(10, 10).unwrap();
        let mut k = Kept::new(1000);
        for id in 1..=3 {
            k.put(id, p());
        }
        assert!(k.get(1).is_none() && k.get(2).is_some() && k.get(3).is_some());
        k.put(2, p());
        k.put(4, p());
        assert!(k.get(3).is_none() && k.get(2).is_some());
        k.retain(|id| id != 2);
        assert!(k.get(2).is_none() && k.get(4).is_some());
        // One larger than all the room is kept alone: the window on the screen.
        k.put(5, Pixmap::new(100, 100).unwrap());
        assert!(k.get(5).is_some() && k.get(4).is_none());
    }

    #[test]
    fn shrinks_the_part_asked_for() {
        // 8x4 BGRx: the left half blue, the right half red.
        let (w, h) = (8u32, 4u32);
        let mut src = vec![0u8; (w * h * 4) as usize];
        for (i, p) in src.chunks_exact_mut(4).enumerate() {
            p[if i % 8 < 4 { 0 } else { 2 }] = 200;
        }
        let p = shrink(&src, (w, h, w * 4), false, true, true, (0.0, 0.0, 8.0, 4.0), (2, 1)).unwrap();
        assert_eq!(p.data(), [0, 0, 200, 255, 200, 0, 0, 255]);
        let right = shrink(&src, (w, h, w * 4), true, true, true, (4.0, 0.0, 4.0, 4.0), (2, 2)).unwrap();
        assert!(right.data().chunks_exact(4).all(|c| c == [200, 0, 0, 255]));
    }
}
