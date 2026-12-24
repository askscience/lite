//! One picture of one window, for the head of its app's menu: straight from the
//! compositor, whatever covers the window (ext-image-copy-capture-v1: sway from 1.12,
//! and Lite's SwayFX, which draws it at the size asked for). Taken once, on a thread
//! with a connection of its own that ends with it; nothing of it exists while no menu
//! is open.

use std::os::fd::AsFd;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use lite_core::sway::Win;
use lite_ui::imageview::{paint_scaled, Quality};
use lite_ui::tiny_skia::{IntSize, Pixmap};
use lite_ui::wayland_client::globals::{registry_queue_init, GlobalListContents};
use lite_ui::wayland_client::protocol::{wl_buffer::WlBuffer, wl_registry::WlRegistry, wl_shm, wl_shm_pool::WlShmPool};
use lite_ui::wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use lite_ui::wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1::{self as handle, ExtForeignToplevelHandleV1},
    ext_foreign_toplevel_list_v1::{self as list, ExtForeignToplevelListV1},
};
use lite_ui::wayland_protocols::ext::image_capture_source::v1::client::{
    ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1, ext_image_capture_source_v1::ExtImageCaptureSourceV1,
};
use lite_ui::wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1::{self as frame, ExtImageCopyCaptureFrameV1},
    ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
    ext_image_copy_capture_session_v1::{self as session, ExtImageCopyCaptureSessionV1},
};
use lite_ui::{Canvas, R};

/// The menu does without after this long.
const LIMIT: Duration = Duration::from_millis(1500);

/// The picture wanted.
pub struct Want {
    /// The compositor's name for the window ([`Win::handle`]).
    pub name: String,
    /// The part of the window that is its shadow, at each side, of its width and height.
    pub frame: (f32, f32),
    /// Device pixels.
    pub size: (u32, u32),
    pub radius: f32,
}

/// The shadow a window of Lite's draws around itself where the compositor does not.
pub fn frame_of(w: &Win) -> (f32, f32) {
    let m = if lite_ui::tone::is_lite(&w.app_id) && w.floating && !w.fullscreen { lite_ui::app::window_frame() as f32 } else { 0.0 };
    (m / w.rect.2.max(1) as f32, m / w.rect.3.max(1) as f32)
}

/// Takes it on a thread; `done` runs there when it is ready to be received.
pub fn take(want: Want, done: impl FnOnce() + Send + 'static) -> Receiver<Pixmap> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        if let Some(pm) = picture(&want) {
            let _ = tx.send(pm);
            done();
        }
    });
    rx
}

#[derive(Default)]
struct State {
    handles: Vec<(ExtForeignToplevelHandleV1, String)>,
    size: (u32, u32),
    format: Option<wl_shm::Format>,
    told: bool,
    over: bool,
    done: Option<bool>,
}

macro_rules! ignore {
    ($($t:ty: $d:ty),*) => {$(
        impl Dispatch<$t, $d> for State {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &$d, _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}
ignore!(WlRegistry: GlobalListContents, wl_shm::WlShm: (), WlShmPool: (), WlBuffer: (), ExtForeignToplevelImageCaptureSourceManagerV1: (), ExtImageCaptureSourceV1: (), ExtImageCopyCaptureManagerV1: ());

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    fn event(st: &mut Self, _: &ExtForeignToplevelListV1, ev: list::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let list::Event::Toplevel { toplevel } = ev {
            st.handles.push((toplevel, String::new()));
        }
    }

    event_created_child!(State, ExtForeignToplevelListV1, [list::EVT_TOPLEVEL_OPCODE => (ExtForeignToplevelHandleV1, ())]);
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(st: &mut Self, h: &ExtForeignToplevelHandleV1, ev: handle::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let handle::Event::Identifier { identifier } = ev {
            if let Some(x) = st.handles.iter_mut().find(|x| x.0 == *h) {
                x.1 = identifier;
            }
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for State {
    fn event(st: &mut Self, _: &ExtImageCopyCaptureSessionV1, ev: session::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            session::Event::BufferSize { width, height } => st.size = (width, height),
            session::Event::ShmFormat { format: WEnum::Value(f) } if rank(f).is_some() && st.format.is_none_or(|old| rank(f) < rank(old)) => st.format = Some(f),
            session::Event::Done => st.told = true,
            session::Event::Stopped => st.over = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for State {
    fn event(st: &mut Self, _: &ExtImageCopyCaptureFrameV1, ev: frame::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            frame::Event::Ready => st.done = Some(true),
            frame::Event::Failed { .. } => st.done = Some(false),
            _ => {}
        }
    }
}

/// The formats that can be read, the best first.
fn rank(f: wl_shm::Format) -> Option<usize> {
    use wl_shm::Format::*;
    [Abgr8888, Argb8888, Xbgr8888, Xrgb8888].iter().position(|x| *x == f)
}

/// Handles events until `ok`, at most until `end`.
fn wait(conn: &Connection, q: &mut EventQueue<State>, st: &mut State, end: Instant, ok: impl Fn(&State) -> bool) -> Option<()> {
    use rustix::event::{poll, PollFd, PollFlags};
    loop {
        q.dispatch_pending(st).ok()?;
        if ok(st) {
            return Some(());
        }
        conn.flush().ok()?;
        let Some(g) = q.prepare_read() else { continue };
        let left = end.checked_duration_since(Instant::now())?.as_millis() as i32 + 1;
        let fd = g.connection_fd();
        if poll(&mut [PollFd::new(&fd, PollFlags::IN)], left).ok()? == 0 {
            return None;
        }
        g.read().ok()?;
    }
}

fn picture(want: &Want) -> Option<Pixmap> {
    let end = Instant::now() + LIMIT;
    let conn = Connection::connect_to_env().ok()?;
    let (globals, mut q) = registry_queue_init::<State>(&conn).ok()?;
    let qh = q.handle();
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).ok()?;
    let sources: ExtForeignToplevelImageCaptureSourceManagerV1 = globals.bind(&qh, 1..=1, ()).ok()?;
    let captures: ExtImageCopyCaptureManagerV1 = globals.bind(&qh, 1..=1, ()).ok()?;
    let _list: ExtForeignToplevelListV1 = globals.bind(&qh, 1..=1, ()).ok()?;
    let mut st = State::default();
    q.roundtrip(&mut st).ok()?;
    let window = st.handles.iter().find(|h| h.1 == want.name)?.0.clone();
    let source = sources.create_source(&window, &qh, ());
    let session = captures.create_session(&source, Options::empty(), &qh, ());
    wait(&conn, &mut q, &mut st, end, |s| s.told || s.over)?;
    let format = st.format?;
    if st.over || st.size.0 == 0 || st.size.1 == 0 {
        return None;
    }
    // As wide as is needed for the part that shows, where the compositor can; else whole.
    let whole = st.size;
    let k = (want.size.0 as f32 / (1.0 - 2.0 * want.frame.0) / whole.0 as f32).max(want.size.1 as f32 / (1.0 - 2.0 * want.frame.1) / whole.1 as f32);
    let small = ((whole.0 as f32 * k).ceil() as u32, (whole.1 as f32 * k).ceil() as u32);
    for (w, h) in [small, whole] {
        if w > whole.0 || h > whole.1 {
            continue;
        }
        let bytes = w as usize * h as usize * 4;
        let file = std::fs::File::from(rustix::fs::memfd_create("lite-dock", rustix::fs::MemfdFlags::CLOEXEC).ok()?);
        file.set_len(bytes as u64).ok()?;
        let pool = shm.create_pool(file.as_fd(), i32::try_from(bytes).ok()?, &qh, ());
        let buffer = pool.create_buffer(0, w as i32, h as i32, w as i32 * 4, format, &qh, ());
        st.done = None;
        let f = session.create_frame(&qh, ());
        f.attach_buffer(&buffer);
        f.damage_buffer(0, 0, w as i32, h as i32);
        f.capture();
        wait(&conn, &mut q, &mut st, end, |s| s.done.is_some())?;
        f.destroy();
        if st.done == Some(true) {
            let mut data = vec![0u8; bytes];
            std::os::unix::fs::FileExt::read_exact_at(&file, &mut data, 0).ok()?;
            return cut(data, (w, h), format, want);
        }
    }
    None
}

/// The window's picture without its shadow, cut and scaled to what is wanted; its top
/// left stays, where a page starts.
fn cut(mut data: Vec<u8>, (w, h): (u32, u32), format: wl_shm::Format, want: &Want) -> Option<Pixmap> {
    use wl_shm::Format::*;
    let swap = matches!(format, Argb8888 | Xrgb8888);
    let solid = matches!(format, Xrgb8888 | Xbgr8888);
    for p in data.as_chunks_mut::<4>().0 {
        if swap {
            p.swap(0, 2);
        }
        if solid {
            p[3] = 255;
        }
    }
    let src = Pixmap::from_vec(data, IntSize::from_wh(w, h)?)?;
    let mut out = Pixmap::new(want.size.0.max(1), want.size.1.max(1))?;
    let dest = placed((w as f32, h as f32), want.frame, (out.width() as f32, out.height() as f32));
    let src = lite_ui::image::halved(src, (dest.2, dest.3));
    let (ow, oh) = (out.width(), out.height());
    paint_scaled(&mut Canvas::new(out.as_mut(), 0, 0, ow, oh), src.as_ref(), dest, (0.0, 0.0, ow as f32, oh as f32), Quality::Best);
    lite_ui::canvas::round_corners(&mut out, want.radius);
    Some(out)
}

/// Where the whole picture lies for its part inside `frame` to cover `to` from the top.
fn placed((w, h): (f32, f32), frame: (f32, f32), to: (f32, f32)) -> R {
    let (fx, fy) = (w * frame.0, h * frame.1);
    let k = (to.0 / (w - 2.0 * fx).max(1.0)).max(to.1 / (h - 2.0 * fy).max(1.0));
    // A window taller than the place is centred across.
    let x = (to.0 - (w - 2.0 * fx) * k) / 2.0;
    (x - fx * k, -fy * k, w * k, h * k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shadow_is_left_out() {
        // 100x60 with 10 px of shadow around: the 80x40 inside fills 160x40 from its top.
        assert_eq!(placed((100.0, 60.0), (0.1, 1.0 / 6.0), (160.0, 40.0)), (-20.0, -20.0, 200.0, 120.0));
        assert_eq!(placed((100.0, 200.0), (0.0, 0.0), (50.0, 200.0)), (-25.0, 0.0, 100.0, 200.0));
    }

    #[test]
    fn colors_the_right_way_round() {
        let want = Want { name: String::new(), frame: (0.0, 0.0), size: (2, 1), radius: 0.0 };
        let pm = cut([10u8, 20, 200, 0].repeat(8), (4, 2), wl_shm::Format::Xrgb8888, &want).unwrap();
        assert_eq!(&pm.data()[..4], &[200, 20, 10, 255]);
    }
}
