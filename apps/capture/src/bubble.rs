//! The webcam bubble: a round, dragged and resized picture of the camera above
//! every window (LiteAura's `bubble.js`).
//!
//! The recording draws the camera at the same place, size and corners from the
//! same frames ([`lite_capture_core::bubble`]), so there it is sharp and on time
//! even when this one lags. The compositor moves it by its margins: dragging
//! draws nothing. Its rate follows what a picture costs here.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lite_capture_core::bubble::{self as shape, Style};
use lite_capture_core::session::CameraPlan;
use lite_capture_core::{camera, Rect};
use lite_ui::app::{Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec};
use lite_ui::button::IconButton;
use lite_ui::imageview::{self, Quality};
use lite_ui::tiny_skia::{Color, IntSize, Pixmap};
use lite_ui::{inside, theme, Canvas, R};

use crate::prefs::{Prefs, BORDER, DRAG_SIZES};
use crate::wake::Waker;

/// Between the bubble and the corner of the screen it starts in.
const EDGE: f32 = 24.0;
const GRIP: f32 = 28.0;
/// At most 15 pictures a second, and one part in this many of a processor.
const EVERY: Duration = Duration::from_millis(66);
const SHARE: u32 = 8;

struct FeedState {
    device: Option<PathBuf>,
    style: Style,
    go: bool,
    stop: bool,
    /// What painting the last picture took the window.
    paint: Duration,
    out: Option<Result<Pixmap, String>>,
}

type Shared = Arc<(Mutex<FeedState>, Condvar)>;

enum Drag {
    Move(f32, f32),
    Size { from: f32, x: f32, y: f32 },
}

pub struct Bubble {
    pub id: Id,
    /// Its output (logical pixels of the layout) and its scale.
    out: R,
    scale: f32,
    /// Its corner on that output, and its side.
    x: f32,
    y: f32,
    pub size: f32,
    drag: Option<Drag>,
    pic: Option<Pixmap>,
    pub hover: bool,
    feed: Shared,
}

impl Drop for Bubble {
    fn drop(&mut self) {
        self.feed.0.lock().unwrap().stop = true;
        self.feed.1.notify_all();
        camera::release();
    }
}

/// The bubble's look at `size` device pixels.
fn style(p: &Prefs, size: f32, scale: f32) -> Style {
    let px = ((size * scale / 2.0).round() as u32 * 2).max(32);
    let c = theme::current().color("palette.accent").to_color_u8();
    Style {
        w: px,
        h: px,
        roundness: p.roundness,
        mirror: p.mirror,
        border: if p.border { (BORDER * scale).round() as u32 } else { 0 },
        border_color: format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue()),
        zoom: 1.0,
    }
}

/// A place that keeps the whole bubble on its output.
fn kept(at: (f32, f32), size: f32, out: R) -> (f32, f32) {
    (at.0.min(out.2 - size).max(0.0).round(), at.1.min(out.3 - size).max(0.0).round())
}

impl Bubble {
    pub fn open<A: App>(cx: &mut Cx<A>, p: &Prefs, out: R, scale: f32, waker: Waker) -> Bubble {
        let size = p.size.min(out.2).min(out.3).max(DRAG_SIZES.0);
        let (x, y) = kept(p.at.unwrap_or((out.2 - size - EDGE, out.3 - size - EDGE)), size, out);
        let id = cx.create(LayerSpec {
            layer: Layer::Overlay,
            namespace: "lite-capture-bubble",
            anchor: Anchor::Top | Anchor::Left,
            size: (size as u32, size as u32),
            exclusive: -1,
            margin: (y as i32, 0, 0, x as i32),
            keyboard: KeyboardInteractivity::None,
        });
        let device = (!p.camera_device.is_empty()).then(|| PathBuf::from(&p.camera_device));
        let feed: Shared = Arc::new((Mutex::new(FeedState { device, style: style(p, size, scale), go: true, stop: false, paint: Duration::ZERO, out: None }), Condvar::new()));
        let f2 = feed.clone();
        let _ = std::thread::Builder::new().name("capture-bubble".into()).spawn(move || run(&f2, &waker));
        Bubble { id, out, scale, x, y, size, drag: None, pic: None, hover: false, feed }
    }

    /// New choices of look or camera.
    pub fn restyle<A: App>(&mut self, cx: &mut Cx<A>, p: &Prefs) {
        if self.drag.is_none() && p.size != self.size {
            self.resize(cx, p.size);
        }
        let device = (!p.camera_device.is_empty()).then(|| PathBuf::from(&p.camera_device));
        let mut f = self.feed.0.lock().unwrap();
        (f.device, f.style) = (device, style(p, self.size, self.scale));
        self.feed.1.notify_all();
    }

    /// Grows or shrinks from its corner, moving in when the screen ends.
    fn resize<A: App>(&mut self, cx: &mut Cx<A>, size: f32) {
        let size = size.clamp(DRAG_SIZES.0, DRAG_SIZES.1).min(self.out.2).min(self.out.3).round();
        let (x, y) = kept((self.x, self.y), size, self.out);
        (self.size, self.x, self.y) = (size, x, y);
        if let Some(w) = cx.win(self.id) {
            w.layer().set_size(size as u32, size as u32);
            w.layer().set_margin(y as i32, 0, 0, x as i32);
            if w.configured {
                w.ui.wl.commit();
            }
        }
    }

    /// Where the recording draws it, in layout pixels.
    pub fn plan(&self, p: &Prefs) -> CameraPlan {
        let px = |v: f32| (v * self.scale).round();
        let st = style(p, self.size, self.scale);
        CameraPlan {
            device: (!p.camera_device.is_empty()).then(|| PathBuf::from(&p.camera_device)),
            rect: Rect::new(px(self.out.0 + self.x) as i32, px(self.out.1 + self.y) as i32, st.w, st.h),
            style: st,
        }
    }

    pub fn place(&self) -> (f32, f32) {
        (self.x, self.y)
    }

    fn grip(&self) -> R {
        (self.size - GRIP, self.size - GRIP, GRIP, GRIP)
    }

    // ---------- the picture ----------

    /// Asks for the next picture once the last one is on the screen.
    pub fn ask<A: App>(&self, cx: &mut Cx<A>) {
        if cx.win(self.id).is_none_or(|w| w.ui.frame_pending()) {
            return;
        }
        let mut f = self.feed.0.lock().unwrap();
        if !f.go && f.out.is_none() {
            f.go = true;
            self.feed.1.notify_all();
        }
    }

    /// Takes the picture that came: whether to repaint, or why there is none.
    pub fn take(&mut self) -> Result<bool, String> {
        let out = self.feed.0.lock().unwrap().out.take();
        match out {
            Some(Ok(p)) => {
                self.pic = Some(p);
                Ok(true)
            }
            Some(Err(e)) => Err(e),
            None => Ok(false),
        }
    }

    pub fn paint(&self, cv: &mut Canvas) {
        let t = Instant::now();
        cv.fill(Color::TRANSPARENT);
        let all = (0.0, 0.0, self.size, self.size);
        if let Some(p) = &self.pic {
            imageview::paint_scaled(cv, p.as_ref(), all, all, Quality::Fast);
        }
        if self.hover || self.drag.is_some() {
            let g = self.grip();
            IconButton::new("ui/expand").size(15.0).over_picture().paint(cv, g, 1.0);
        }
        self.feed.0.lock().unwrap().paint = t.elapsed();
    }

    // ---------- the pointer ----------

    pub fn press(&mut self, x: f32, y: f32) {
        self.drag = Some(if inside(self.grip(), x, y) { Drag::Size { from: self.size, x, y } } else { Drag::Move(x, y) });
    }

    /// Follows the pointer, one step a frame: until the compositor showed the
    /// last step, where the pointer is on the bubble says nothing yet.
    /// Whether the bubble changed.
    pub fn motion<A: App>(&mut self, cx: &mut Cx<A>, p: &Prefs, x: f32, y: f32) -> bool {
        let qh = cx.qh.clone();
        match self.drag {
            None => false,
            Some(Drag::Move(gx, gy)) => {
                let Some(w) = cx.win(self.id).filter(|w| w.configured && w.ui.shown() && !w.ui.frame_pending()) else { return false };
                let at = kept((self.x + x - gx, self.y + y - gy), self.size, self.out);
                if at == (self.x, self.y) {
                    return false;
                }
                (self.x, self.y) = at;
                w.layer().set_margin(at.1 as i32, 0, 0, at.0 as i32);
                w.ui.commit_frame(&qh);
                true
            }
            Some(Drag::Size { from, x: gx, y: gy }) => {
                // Its corner stays: the pointer's place on it is enough.
                let room = (self.out.2 - self.x).min(self.out.3 - self.y);
                let size = (from + (x - gx).max(y - gy)).clamp(DRAG_SIZES.0, DRAG_SIZES.1).min(room).round();
                if size == self.size {
                    return false;
                }
                self.resize(cx, size);
                self.feed.0.lock().unwrap().style = style(p, size, self.scale);
                true
            }
        }
    }

    /// The drag ended; whether there was one.
    pub fn release(&mut self) -> bool {
        self.drag.take().is_some()
    }
}

fn run(feed: &(Mutex<FeedState>, Condvar), waker: &Waker) {
    let mut latest: Option<Arc<camera::Latest>> = None;
    let mut open: Option<PathBuf> = None;
    let mut b: Option<shape::Bubble> = None;
    let mut seen = 0;
    let mut px = Vec::new();
    loop {
        let (device, look, paint) = {
            let mut s = feed.0.lock().unwrap();
            while !s.go && !s.stop {
                s = feed.1.wait(s).unwrap();
            }
            if s.stop {
                return;
            }
            (s.device.clone(), s.style.clone(), s.paint)
        };
        let fail = |e: String| {
            let mut s = feed.0.lock().unwrap();
            (s.out, s.go) = (Some(Err(e)), false);
            drop(s);
            waker.wake();
        };
        // The camera that is open may be another by now: the recording asked for
        // a bigger picture, or nobody read it for a while.
        if latest.as_ref().is_none_or(|l| l.is_closed()) || open != device {
            // Unplugged, or never there: said once, the window closes the bubble.
            if let Some(e) = latest.as_ref().and_then(|l| l.error.lock().unwrap().clone()) {
                return fail(e);
            }
            match camera::acquire(device.as_deref(), (look.w, look.h)) {
                Ok(l) => (latest, open, seen) = (Some(l), device, 0),
                Err(e) => return fail(e.to_string()),
            }
        }
        let Some(l) = latest.clone() else { continue };
        camera::touch();
        let t = Instant::now();
        {
            let frame = l.frame.lock().unwrap();
            if l.seq.load(Ordering::Acquire) == seen {
                let _ = l.signal.wait_timeout(frame, Duration::from_secs(1));
                continue;
            }
            seen = l.seq.load(Ordering::Acquire);
            if b.as_ref().is_none_or(|b| b.style != look) {
                b = Some(shape::Bubble::new(look));
            }
            if let Some(b) = &mut b {
                b.update(&frame);
            }
        }
        let Some(b) = &b else { continue };
        b.rgba(&mut px);
        let (w, h) = b.size();
        let pic = IntSize::from_wh(w as u32, h as u32).and_then(|s| Pixmap::from_vec(px.clone(), s));
        let cost = t.elapsed() + paint;
        let mut s = feed.0.lock().unwrap();
        (s.out, s.go) = (pic.map(Ok), false);
        waker.wake();
        let _ = feed.1.wait_timeout_while(s, EVERY.max(cost * SHARE).saturating_sub(cost), |s| !s.stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bubble_stays_on_its_screen() {
        let out = (1024.0, 0.0, 1024.0, 600.0);
        assert_eq!(kept((900.0, 500.0), 240.0, out), (784.0, 360.0));
        assert_eq!(kept((-5.0, 10.0), 240.0, out), (0.0, 10.0));
        // A screen smaller than the bubble shows its corner.
        assert_eq!(kept((10.0, 10.0), 240.0, (0.0, 0.0, 200.0, 200.0)), (0.0, 0.0));
    }

    #[test]
    fn its_picture_has_the_screens_pixels() {
        let p = Prefs { border: true, ..Prefs::default() };
        let s = style(&p, 240.0, 1.5);
        assert_eq!((s.w, s.h, s.border), (360, 360, 6));
        assert_eq!(s.border_color.len(), 7);
        assert_eq!(style(&p, 241.0, 1.0).w % 2, 0);
    }
}
