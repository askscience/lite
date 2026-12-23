//! The source as it looks before anything records: a small live picture of the
//! screen, a window or a region for the window's stage.
//!
//! A thread of its own reads the screen through the same damage-only copy the
//! recording uses and shrinks the parts that changed. The window asks for one
//! picture at a time, once the last one is on the screen: a hidden window never
//! asks, and an unchanged screen answers nothing, so both cost nothing.
//!
//! The rate and the number of pixels read follow what a picture costs here
//! ([`Load`]), measured as it goes.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lite_capture_core::picture::{fit_size, Shrink};
use lite_capture_core::screen::Screen;
use lite_capture_core::Rect;

use crate::wake::Waker;

/// The shortest wait between two pictures (LiteAura's twice a second).
const EVERY: Duration = Duration::from_millis(500);
/// The longest one, however slow the computer.
const SLOWEST: Duration = Duration::from_secs(4);
/// Pictures take at most one part in this many of the time.
const SHARE: u32 = 20;
/// A whole picture that takes longer reads fewer pixels from then on.
const HEAVY: Duration = Duration::from_millis(40);
/// How long to wait for a change before looking again at what is asked.
const PATIENCE: Duration = Duration::from_secs(5);

/// What pictures cost, and what follows from it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Load {
    /// Rows and columns read: 1 all, 2 every second, 3 every third.
    pub step: usize,
    pub wait: Duration,
}

impl Load {
    pub const START: Load = Load { step: 1, wait: EVERY };

    /// After a picture that took `took` for `part` (0 to 1) of its pixels.
    pub fn after(self, took: Duration, part: f32) -> Load {
        let whole = took.div_f32(part.clamp(0.05, 1.0));
        let step = if part > 0.2 && whole > HEAVY { (self.step + 1).min(3) } else { self.step };
        Load { step, wait: (took * SHARE).clamp(EVERY, SLOWEST) }
    }
}

/// A picture ready to show.
pub struct Picture {
    pub w: u32,
    pub h: u32,
    /// RGBA, opaque.
    pub px: Vec<u8>,
    /// The size of what it shows, in layout pixels.
    pub of: (u32, u32),
}

#[derive(Clone, Copy, PartialEq, Default)]
struct Want {
    /// Layout pixels; `None`: the whole screen.
    rect: Option<Rect>,
    max: (u32, u32),
}

#[derive(Default)]
struct State {
    want: Want,
    go: bool,
    stop: bool,
    out: Option<Result<Picture, String>>,
}

pub struct Look {
    st: Arc<(Mutex<State>, Condvar)>,
    asked: Option<Want>,
}

impl Drop for Look {
    fn drop(&mut self) {
        self.st.0.lock().unwrap().stop = true;
        self.st.1.notify_all();
    }
}

impl Look {
    pub fn new(waker: Waker) -> Look {
        let st: Arc<(Mutex<State>, Condvar)> = Arc::default();
        let s2 = st.clone();
        let _ = std::thread::Builder::new().name("capture-look".into()).spawn(move || run(&s2, &waker));
        Look { st, asked: None }
    }

    /// The window can show a picture of `rect` in `max` device pixels.
    pub fn ask(&mut self, rect: Option<Rect>, max: (u32, u32)) {
        let want = Want { rect, max };
        if self.asked == Some(want) || max.0 < 2 || max.1 < 2 {
            return;
        }
        self.asked = Some(want);
        let mut s = self.st.0.lock().unwrap();
        (s.want, s.go) = (want, true);
        self.st.1.notify_all();
    }

    /// A picture was asked for and has not come.
    pub fn waiting(&self) -> bool {
        self.asked.is_some()
    }

    /// The picture that came, if one did.
    pub fn take(&mut self) -> Option<Result<Picture, String>> {
        let p = self.st.0.lock().unwrap().out.take();
        if p.is_some() {
            self.asked = None;
        }
        p
    }
}

fn run(st: &(Mutex<State>, Condvar), waker: &Waker) {
    let mut screen: Option<Screen> = None;
    let mut shown: Option<(Want, Rect, Shrink)> = None;
    let mut load = Load::START;
    let publish = |out: Result<Picture, String>| {
        let mut s = st.0.lock().unwrap();
        (s.out, s.go) = (Some(out), false);
        drop(s);
        waker.wake();
    };
    loop {
        let want = {
            let mut s = st.0.lock().unwrap();
            while !s.go && !s.stop {
                s = st.1.wait(s).unwrap();
            }
            if s.stop {
                return;
            }
            s.want
        };
        let sc = match &mut screen {
            Some(s) => s,
            None => match Screen::open(false) {
                Ok(s) => screen.insert(s),
                Err(e) => return publish(Err(e.to_string())),
            },
        };
        let bounds = sc.bounds();
        let src = want.rect.map_or(bounds, |r| r.intersect(&bounds));
        if src.is_empty() {
            // Off the screen (another workspace, a closed window): asked again later.
            let s = st.0.lock().unwrap();
            let _ = st.1.wait_timeout_while(s, EVERY, |s| !s.stop && s.want == want);
            continue;
        }
        let fresh = shown.as_ref().is_none_or(|(w, r, _)| (*w, *r) != (want, src));
        // A new choice changes the window itself, so the wait ends then too.
        let dirty = match sc.wait(if fresh { Duration::ZERO } else { PATIENCE }) {
            Ok(d) => d,
            Err(e) => return publish(Err(e.to_string())),
        };
        if fresh {
            let (w, h) = fit_size((src.w, src.h), want.max);
            shown = Some((want, src, Shrink::new(w, h)));
        }
        let Some((_, _, small)) = shown.as_mut() else { continue };
        small.step = load.step;
        let of = (src.w, src.h);
        let areas: Vec<Rect> = if fresh {
            vec![Rect::new(0, 0, small.w, small.h)]
        } else {
            dirty.iter().map(|d| d.intersect(&src)).filter(|d| !d.is_empty()).map(|d| small.touched(Rect::new(d.x - src.x, d.y - src.y, d.w, d.h), of)).collect()
        };
        if areas.is_empty() {
            continue;
        }
        let stride = bounds.w as usize * 4;
        let from = &sc.pixels()[src.y as usize * stride + src.x as usize * 4..];
        let t = Instant::now();
        let mut changed = fresh;
        for a in &areas {
            changed |= small.update(from, stride, of, *a);
        }
        let part = areas.iter().map(Rect::area).sum::<u64>() as f32 / (small.w * small.h).max(1) as f32;
        load = load.after(t.elapsed(), part);
        if changed {
            publish(Ok(Picture { w: small.w, h: small.h, px: small.px.clone(), of }));
        }
        let s = st.0.lock().unwrap();
        let _ = st.1.wait_timeout_while(s, load.wait, |s| !s.stop && s.want == want);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_computers_read_less_and_less_often() {
        let ms = Duration::from_millis;
        let l = Load::START.after(ms(5), 1.0);
        assert_eq!(l, Load { step: 1, wait: EVERY });
        // 60 ms for a whole picture: fewer pixels, at most a twentieth of the time.
        let l = Load::START.after(ms(60), 1.0);
        assert_eq!(l, Load { step: 2, wait: ms(1200) });
        assert_eq!(l.after(ms(60), 1.0).step, 3);
        assert_eq!(l.after(ms(900), 1.0).wait, SLOWEST);
        // A corner says little about the whole.
        assert_eq!(Load::START.after(ms(10), 0.1).step, 1);
        assert_eq!(Load::START.after(ms(30), 0.5).step, 2);
    }
}
