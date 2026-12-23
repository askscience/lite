//! Pictures of windows straight from the compositor, whatever covers them and on
//! whichever workspace they are (ext-image-copy-capture-v1 with
//! ext-foreign-toplevel-list-v1): sway from 1.12, and Lite's SwayFX, which draws a
//! window at the size asked for on the GPU (docs/packaging.md).
//!
//! Nothing of this exists while the overview is closed.

use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use lite_ui::sprites::{Picture, Stage};
use lite_ui::wayland_client::globals::{registry_queue_init, GlobalListContents};
use lite_ui::wayland_client::protocol::{wl_registry::WlRegistry, wl_shm};
use lite_ui::wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use lite_ui::wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1::{self as handle, ExtForeignToplevelHandleV1},
    ext_foreign_toplevel_list_v1::{self as list, ExtForeignToplevelListV1},
};
use lite_ui::wayland_protocols::ext::image_capture_source::v1::client::{
    ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1, ext_image_capture_source_v1::ExtImageCaptureSourceV1,
};
use lite_ui::wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1::{self as frame, ExtImageCopyCaptureFrameV1, FailureReason},
    ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
    ext_image_copy_capture_session_v1::{self as session, ExtImageCopyCaptureSessionV1},
};

use crate::grab;

/// A window that goes on changing is taken again at most this often, and the slower
/// the compositor takes it, the less often.
const PACE: Duration = Duration::from_millis(33);
const PACE_MAX: Duration = Duration::from_millis(500);
/// A window that cannot be taken is left alone after this many times.
const TRIES: u8 = 3;

/// One window being taken.
struct Cap {
    id: i64,
    session: ExtImageCopyCaptureSessionV1,
    source: ExtImageCaptureSourceV1,
    /// The width wanted, device pixels.
    want: u32,
    /// What is cut off at each side, as a part of the width and of the height: the
    /// shadow a window of Lite's draws around itself where the compositor does not.
    crop: (f32, f32),
    /// Taken again when it changes.
    follow: bool,
    /// What the compositor offers: the window's size, and a format it writes.
    size: (u32, u32),
    format: Option<wl_shm::Format>,
    told: bool,
    /// The compositor takes only pictures as large as the window.
    full: bool,
    frame: Option<(ExtImageCopyCaptureFrameV1, Picture, Instant)>,
    done: Option<Result<(), bool>>,
    /// The picture is being made small, on a thread: the full one and the small one.
    making: Option<Receiver<(Picture, Picture)>>,
    began: Instant,
    /// A picture that was shown and can be written again.
    spare: Option<Picture>,
    due: Option<Instant>,
    pace: Duration,
    tries: u8,
    over: bool,
}

impl Drop for Cap {
    fn drop(&mut self) {
        if let Some((f, _, _)) = self.frame.take() {
            f.destroy();
        }
        self.session.destroy();
        self.source.destroy();
    }
}

#[derive(Default)]
struct State {
    handles: Vec<(ExtForeignToplevelHandleV1, String)>,
    caps: Vec<Cap>,
}

macro_rules! ignore {
    ($($t:ty: $d:ty),*) => {$(
        impl Dispatch<$t, $d> for State {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &$d, _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}
ignore!(WlRegistry: GlobalListContents, ExtForeignToplevelImageCaptureSourceManagerV1: (), ExtImageCaptureSourceV1: (), ExtImageCopyCaptureManagerV1: ());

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
        match ev {
            handle::Event::Identifier { identifier } => {
                if let Some(x) = st.handles.iter_mut().find(|x| x.0 == *h) {
                    x.1 = identifier;
                }
            }
            handle::Event::Closed => {
                st.handles.retain(|x| x.0 != *h);
                h.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, i64> for State {
    fn event(st: &mut Self, s: &ExtImageCopyCaptureSessionV1, ev: session::Event, _: &i64, _: &Connection, _: &QueueHandle<Self>) {
        let Some(c) = st.caps.iter_mut().find(|c| c.session == *s) else { return };
        match ev {
            session::Event::BufferSize { width, height } => {
                (c.size, c.format, c.told) = ((width, height), None, false);
            }
            session::Event::ShmFormat { format: WEnum::Value(f) } => {
                use wl_shm::Format::*;
                // RGBA first: nothing to turn around then.
                let rank = |f| [Abgr8888, Argb8888, Xbgr8888, Xrgb8888].iter().position(|x| *x == f);
                if rank(f).is_some() && c.format.is_none_or(|old| rank(f) < rank(old)) {
                    c.format = Some(f);
                }
            }
            session::Event::Done => c.told = true,
            session::Event::Stopped => c.over = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, i64> for State {
    fn event(st: &mut Self, f: &ExtImageCopyCaptureFrameV1, ev: frame::Event, _: &i64, _: &Connection, _: &QueueHandle<Self>) {
        let Some(c) = st.caps.iter_mut().find(|c| c.frame.as_ref().is_some_and(|x| x.0 == *f)) else { return };
        match ev {
            frame::Event::Ready => c.done = Some(Ok(())),
            frame::Event::Failed { reason } => c.done = Some(Err(matches!(reason, WEnum::Value(FailureReason::BufferConstraints)))),
            _ => {}
        }
    }
}

pub struct Live {
    queue: EventQueue<State>,
    qh: QueueHandle<State>,
    list: ExtForeignToplevelListV1,
    sources: ExtForeignToplevelImageCaptureSourceManagerV1,
    captures: ExtImageCopyCaptureManagerV1,
    st: State,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.st.caps.clear();
        for (h, _) in self.st.handles.drain(..) {
            h.destroy();
        }
        self.list.stop();
        self.list.destroy();
        self.sources.destroy();
        self.captures.destroy();
        let _ = self.queue.flush();
    }
}

impl Live {
    /// On the connection `shm` belongs to. `None` when the compositor cannot take
    /// single windows.
    pub fn new(shm: &wl_shm::WlShm) -> Option<Live> {
        if std::env::var_os("LITE_OVERVIEW_NO_CAPTURE").is_some() {
            return None;
        }
        let conn = Connection::from_backend(shm.backend().upgrade()?);
        let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
        let qh = queue.handle();
        let sources = globals.bind(&qh, 1..=1, ()).ok()?;
        let captures = globals.bind(&qh, 1..=1, ()).ok()?;
        let list = globals.bind(&qh, 1..=1, ()).ok()?;
        let mut live = Live { queue, qh, list, sources, captures, st: State::default() };
        // The windows and their names.
        live.queue.roundtrip(&mut live.st).ok()?;
        Some(live)
    }

    /// Wants a picture `width` device pixels wide of window `id`, which the
    /// compositor calls `name`; `crop` off each side; with
    /// `follow` a new one whenever it changes.
    pub fn want(&mut self, id: i64, name: &str, width: u32, crop: (f32, f32), follow: bool) {
        if let Some(c) = self.st.caps.iter_mut().find(|c| c.id == id) {
            // The same size, or nearly (a window is not taken again for a hair).
            if c.want.abs_diff(width) * 20 <= width {
                c.follow = follow;
                return;
            }
        }
        self.st.caps.retain(|c| c.id != id);
        let Some((h, _)) = self.st.handles.iter().find(|h| !name.is_empty() && h.1 == name) else { return };
        let source = self.sources.create_source(h, &self.qh, ());
        let session = self.captures.create_session(&source, Options::empty(), &self.qh, id);
        self.st.caps.push(Cap { id, session, source, want: width, crop, follow, size: (0, 0), format: None, told: false, full: crop != (0.0, 0.0), frame: None, done: None, making: None, began: Instant::now(), spare: None, due: Some(Instant::now()), pace: PACE, tries: 0, over: false });
    }

    /// Only these windows are taken from now on.
    pub fn keep(&mut self, ids: impl Fn(i64) -> bool) {
        self.st.caps.retain(|c| ids(c.id));
    }

    /// Whether window `id` is on its way for the first time.
    pub fn waits_for(&self, id: i64) -> bool {
        self.st.caps.iter().any(|c| c.id == id && !c.over && c.tries < TRIES && c.pace == PACE && c.due.is_some())
    }

    /// Gives back a picture that is not shown any more.
    pub fn give(&mut self, id: i64, p: Picture) {
        if let Some(c) = self.st.caps.iter_mut().find(|c| c.id == id && !c.full) {
            c.spare = Some(p);
        }
    }

    /// Handles what came, asks for what is due, and hands out the pictures that are
    /// done.
    pub fn pump(&mut self, stage: &Stage) -> Vec<(i64, Picture)> {
        let _ = self.queue.dispatch_pending(&mut self.st);
        let mut out = Vec::new();
        let now = Instant::now();
        for c in &mut self.st.caps {
            if let Some((full, small)) = c.making.as_ref().and_then(|m| m.try_recv().ok()) {
                (c.making, c.spare) = (None, Some(full));
                c.paced(now);
                out.push((c.id, small));
            }
            if let Some(done) = c.done.take() {
                let Some((f, pic, t0)) = c.frame.take() else { continue };
                f.destroy();
                match done {
                    Ok(()) => {
                        c.tries = 0;
                        c.began = t0;
                        if !c.full && !swapped(c.format) {
                            c.paced(now);
                            out.push((c.id, pic));
                        } else {
                            c.make(stage, pic);
                        }
                    }
                    Err(wrong_size) => {
                        c.tries += 1;
                        c.full |= wrong_size;
                        c.due = (c.tries < TRIES).then_some(now);
                    }
                }
            }
            if c.follow && c.due.is_none() && c.making.is_none() && c.tries < TRIES && c.pace != PACE {
                c.due = Some(now);
            }
            if c.over || !c.told || c.frame.is_some() || c.making.is_some() || c.due.is_none_or(|d| d > now) || c.size.0 == 0 {
                continue;
            }
            let Some(format) = c.format else { continue };
            let (w, h) = if c.full || swapped(Some(format)) { c.size } else { (c.width(), c.height()) };
            let spare = c.spare.take().filter(|p| p.size() == (w, h) && !p.busy());
            let Some(pic) = spare.or_else(|| stage.picture_as(w, h, format)) else { continue };
            let f = c.session.create_frame(&self.qh, c.id);
            f.attach_buffer(pic.buffer());
            f.damage_buffer(0, 0, w as i32, h as i32);
            f.capture();
            c.frame = Some((f, pic, now));
        }
        let _ = self.queue.flush();
        out
    }

    /// When the next picture is due.
    pub fn next(&self) -> Option<Duration> {
        let now = Instant::now();
        if self.st.caps.iter().any(|c| c.making.is_some()) {
            return Some(Duration::from_millis(3));
        }
        self.st.caps.iter().filter(|c| !c.over && c.told && c.frame.is_none()).filter_map(|c| c.due).map(|d| d.saturating_duration_since(now)).min()
    }
}

/// Whether red and blue stand the other way round in memory.
fn swapped(f: Option<wl_shm::Format>) -> bool {
    matches!(f, Some(wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888))
}

impl Cap {
    /// The part of the window that is shown, device pixels.
    fn part(&self) -> (f32, f32, f32, f32) {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let (x, y) = (w * self.crop.0, h * self.crop.1);
        (x, y, (w - 2.0 * x).max(1.0), (h - 2.0 * y).max(1.0))
    }

    fn width(&self) -> u32 {
        self.want.min(self.part().2.round() as u32).max(1)
    }

    fn height(&self) -> u32 {
        let p = self.part();
        (p.3 as f64 * self.width() as f64 / p.2 as f64).round().max(1.0) as u32
    }

    /// The picture that began at `began` is done: when the next one is due.
    fn paced(&mut self, now: Instant) {
        // The first one says what a picture of this window costs.
        if self.pace == PACE {
            self.pace = (now - self.began).mul_f32(8.0).clamp(PACE + Duration::from_millis(1), PACE_MAX);
        }
        self.due = self.follow.then(|| self.began + self.pace);
    }

    /// Makes the picture wanted from one as large as the window, beside the drawing.
    fn make(&mut self, stage: &Stage, full: Picture) {
        let Some(mut p) = stage.picture(self.width(), self.height()) else { return self.due = None };
        let (w, h) = full.size();
        let solid = matches!(self.format, Some(wl_shm::Format::Xrgb8888 | wl_shm::Format::Xbgr8888));
        let (swap, part) = (swapped(self.format), self.part());
        let (tx, rx) = channel();
        self.making = Some(rx);
        std::thread::spawn(move || {
            if let Some(small) = grab::shrink(full.data(), (w, h, w * 4), false, swap, solid, part, p.size()) {
                p.copy(&small);
            }
            let _ = tx.send((full, p));
        });
    }
}
