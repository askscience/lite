//! The moving wallpaper: plays a [`crate::film`] over the still one.
//!
//! On every output the film is a subsurface of the background's own surface
//! ([`lite_ui::video`]), at the film's size: the compositor scales it, and redraws only
//! the areas a frame changed. All outputs show the same frame, unpacked once.
//!
//! A frame is made only when its time has come and an output asked for one, so nothing
//! runs while no output shows the wallpaper: the compositor asks for no frame of a
//! surface that is hidden, on a screen that is off or under the lock screen. On top of
//! that it pauses while windows fill the screen (their gaps and glass would let it
//! through) and when nobody was at the computer for a while ([`Idle`]).

use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

use lite_core::sway::{self, Ipc};
use lite_core::wallpaper;
use lite_ui::app::{App, Cx, Id};
use lite_ui::idle::Idle;
use lite_ui::video::{FrameTarget, VideoView};

use crate::film::{Area, Film};

/// Without input for this long, nobody watches.
const IDLE: Duration = Duration::from_secs(120);
/// Windows come and go in groups: the screen is looked at once they rest.
const REST: Duration = Duration::from_millis(150);
/// sway does not say when a floating window is moved or resized: with one on screen the
/// look is repeated this often.
const AGAIN: Duration = Duration::from_secs(2);
/// How far around a window it counts as covered: the gaps between tiles, the borders.
const AROUND: i32 = 24;

/// One output.
struct Screen {
    id: Id,
    size: (u32, u32),
    view: VideoView,
    target: FrameTarget,
    /// For each buffer, what changed since it was drawn.
    stale: [Vec<Area>; 2],
    /// What changed since the frame on screen.
    fresh: Vec<Area>,
}

pub struct Moving {
    pub which: usize,
    film: Film,
    canvas: Vec<u32>,
    screens: Vec<Screen>,
    /// When the next frame comes; none after the last round.
    due: Option<Instant>,
    idle: Option<Idle>,
    away: bool,
    /// sway's window and workspace events, to know whether windows cover the screens.
    ipc: Option<Ipc>,
    covered: bool,
    /// Whether a floating window is on screen.
    floats: bool,
    look_at: Option<Instant>,
}

/// The part of a `pic` picture that covers a `w` x `h` screen (x, y, width, height).
fn part(pic: (u32, u32), (w, h): (u32, u32)) -> (f64, f64, f64, f64) {
    let (pw, ph) = (pic.0 as f64, pic.1 as f64);
    let k = (w as f64 / pw).max(h as f64 / ph);
    // Whole 1/256ths, as the protocol counts, never past the picture's edge.
    let grain = |v: f64| (v * 256.0).floor() / 256.0;
    let (cw, ch) = (grain((w as f64 / k).min(pw)), grain((h as f64 / k).min(ph)));
    (grain((pw - cw) / 2.0), grain((ph - ch) / 2.0), cw, ch)
}

/// Adds areas to a list, which becomes the whole picture when it grows long.
fn add(to: &mut Vec<Area>, areas: &[Area], size: (u32, u32)) {
    if to.len() + areas.len() > 96 {
        to.clear();
        to.push((0, 0, size.0, size.1));
    } else if to.first() != Some(&(0, 0, size.0, size.1)) {
        to.extend_from_slice(areas);
    }
}

impl Screen {
    fn new<A: App>(cx: &mut Cx<A>, id: Id, film: (u32, u32)) -> Option<Screen> {
        let size = cx.size(id)?;
        let w = cx.win(id)?;
        let mut view = VideoView::new(&w.ui.wl, w.ui.scale(), w.ui.has_viewport()).map_err(|e| eprintln!("lite-background: {e}")).ok()?;
        let mut target = view.target()?;
        target.set_format(film.0, film.1, 2).map_err(|e| eprintln!("lite-background: {e}")).ok()?;
        let all = vec![(0, 0, film.0, film.1)];
        let mut s = Screen { id, size: (0, 0), view, target, stale: [all.clone(), all.clone()], fresh: all };
        s.resize(cx, size, film);
        Some(s)
    }

    fn resize<A: App>(&mut self, cx: &mut Cx<A>, size: (u32, u32), film: (u32, u32)) {
        if size == self.size {
            return;
        }
        self.size = size;
        self.view.crop(part(film, size));
        self.view.place(Some((0.0, 0.0, size.0 as f32, size.1 as f32)));
        // The place applies with the next picture of the surface below.
        cx.mark_area(self.id, (0.0, 0.0, 1.0, 1.0));
    }

    /// Shows what is new, if the compositor asked and a buffer is free.
    fn show(&mut self, canvas: &[u32], width: u32) {
        if self.fresh.is_empty() || !self.target.asked() {
            return;
        }
        let Some(i) = (0..2).find(|&i| !self.target.busy(i)) else { return };
        // SAFETY: any four bytes of a u32 are bytes; the slice covers the same memory.
        let canvas = unsafe { std::slice::from_raw_parts(canvas.as_ptr().cast::<u8>(), canvas.len() * 4) };
        let row = width as usize * 4;
        let to = self.target.pixels(i);
        for a in self.stale[i].drain(..) {
            let (x, n) = (a.0 as usize * 4, a.2 as usize * 4);
            for y in a.1 as usize..(a.1 + a.3) as usize {
                let at = y * row + x;
                to[at..at + n].copy_from_slice(&canvas[at..at + n]);
            }
        }
        if self.target.present_areas(i, &self.fresh) {
            self.fresh.clear();
        }
    }
}

/// Whether windows cover `area`: looked at in a grid of points.
fn covers(area: (i32, i32, i32, i32), windows: &[(i32, i32, i32, i32)]) -> bool {
    const N: i32 = 12;
    (0..N * N).all(|i| {
        let at = |from: i32, len: i32, k: i32| from + len * (2 * k + 1) / (2 * N);
        let (x, y) = (at(area.0, area.2, i % N), at(area.1, area.3, i / N));
        windows.iter().any(|w| x >= w.0 - AROUND && x < w.0 + w.2 + AROUND && y >= w.1 - AROUND && y < w.1 + w.3 + AROUND)
    })
}

impl Moving {
    /// The film of wallpaper `which`, when it has one that can be shown.
    pub fn open<A: App>(cx: &mut Cx<A>, which: usize) -> Option<Moving> {
        let mut film = match Film::open(&wallpaper::film_file(which)) {
            Ok(f) => f,
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    eprintln!("lite-background: the moving wallpaper: {e}");
                }
                return None;
            }
        };
        let mut canvas = vec![0; film.canvas_len()];
        let ms = film.step(&mut canvas).map_err(|e| eprintln!("lite-background: the moving wallpaper: {e}")).ok()??;
        let due = Instant::now() + Duration::from_millis(ms as u64);
        let ipc = Ipc::connect_to(r#"["window","workspace"]"#);
        let mut m = Moving { which, film, canvas, screens: Vec::new(), due: Some(due), idle: None, away: false, look_at: ipc.is_some().then(Instant::now), ipc, covered: false, floats: false };
        m.outputs(cx);
        Some(m)
    }

    /// The outputs came, went or changed size.
    pub fn outputs<A: App>(&mut self, cx: &mut Cx<A>) {
        let ids: Vec<Id> = cx.covers().collect();
        self.screens.retain(|s| ids.contains(&s.id));
        for id in ids {
            let ready = cx.win(id).is_some_and(|w| w.configured);
            let Some(size) = cx.size(id).filter(|s| ready && s.0 > 0 && s.1 > 0) else { continue };
            let film = self.film.size;
            if let Some(s) = self.screens.iter_mut().find(|s| s.id == id) {
                s.resize(cx, size, film);
            } else if let Some(s) = Screen::new(cx, id, film) {
                self.screens.push(s);
            }
        }
        if self.idle.is_none() {
            // Tests do not wait two minutes.
            let after = std::env::var("LITE_WALLPAPER_IDLE").ok().and_then(|s| s.parse().ok()).map_or(IDLE, Duration::from_secs);
            self.idle = self.screens.first().and_then(|s| cx.win(s.id)).and_then(|w| Idle::new(&w.ui.wl, after));
        }
        self.look_at = self.ipc.is_some().then(|| Instant::now() + REST);
    }

    /// A surface of the background is gone: its subsurface goes first.
    pub fn closed(&mut self, id: Id) {
        self.screens.retain(|s| s.id != id);
    }

    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.ipc.as_ref().map(|i| i.events.as_fd())
    }

    /// sway has news of its windows.
    pub fn fd_ready(&mut self) {
        let Some(ipc) = self.ipc.as_mut() else { return };
        let mut any = false;
        let alive = ipc.drain_each(|ty, body| {
            // A terminal's title changes all the time and moves nothing.
            any |= ty != sway::EVENT_WINDOW || !matches!(sway::window_event(body), Some((c, _)) if ["title", "focus", "mark", "urgent"].contains(&c.as_str()));
        });
        if any {
            // Not later than a look that is due anyway.
            let soon = Instant::now() + REST;
            self.look_at = Some(self.look_at.map_or(soon, |t| t.min(soon)));
        }
        if !alive {
            (self.ipc, self.covered, self.floats, self.look_at) = (None, false, false, None);
        }
    }

    fn look(&mut self) {
        let Some(ipc) = self.ipc.as_mut() else { return };
        let areas = ipc.free_areas();
        let mut windows = ipc.windows();
        windows.retain(|w| w.visible);
        self.floats = windows.iter().any(|w| w.floating && !w.fullscreen);
        let windows: Vec<_> = windows.iter().map(|w| w.rect).collect();
        self.covered = !areas.is_empty() && areas.iter().all(|a| covers(a.1, &windows));
        // While it plays, the next frame asks for the next look.
        if self.covered && self.floats && !self.away {
            self.look_at = Some(Instant::now() + AGAIN);
        }
    }

    fn paused(&self) -> bool {
        self.covered || self.away
    }

    /// Whether an output waits for a frame.
    fn asked(&self) -> bool {
        self.screens.iter().any(|s| s.fresh.is_empty() && s.target.asked())
    }

    /// Shows the next frame when it is time. An error: the film cannot be played on.
    pub fn tick(&mut self) -> io::Result<()> {
        let now = Instant::now();
        let away = self.idle.as_mut().is_some_and(Idle::now);
        if self.away && !away && self.ipc.is_some() {
            self.look_at = Some(now);
        }
        self.away = away;
        if self.look_at.is_some_and(|t| now >= t) {
            self.look_at = None;
            self.look();
        }
        for s in &self.screens {
            s.target.pump(None);
        }
        if let Some(due) = self.due.filter(|d| now >= *d && !self.paused() && self.asked()) {
            self.due = self.film.step(&mut self.canvas)?.map(|ms| {
                let ms = Duration::from_millis(ms as u64);
                // After a pause it goes on from here, with nothing to catch up.
                if now - due > ms { now + ms } else { due + ms }
            });
            if self.floats && self.look_at.is_none() {
                self.look_at = Some(now + AGAIN);
            }
            let size = self.film.size;
            for s in &mut self.screens {
                for list in s.stale.iter_mut().chain([&mut s.fresh]) {
                    add(list, &self.film.areas, size);
                }
            }
        }
        for s in &mut self.screens {
            s.show(&self.canvas, self.film.size.0);
        }
        Ok(())
    }

    pub fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        // Nobody asked for a frame: the compositor's word wakes the loop.
        let frame = self.due.filter(|_| !self.paused() && self.asked());
        [frame, self.look_at].into_iter().flatten().min().map(|t| t.saturating_duration_since(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_film_covers_the_screen() {
        assert_eq!(part((1000, 500), (1000, 500)), (0.0, 0.0, 1000.0, 500.0));
        assert_eq!(part((1000, 500), (500, 500)), (250.0, 0.0, 500.0, 500.0));
        assert_eq!(part((300, 400), (1024, 600)).2, 300.0);
        for screen in [(1024, 600), (1536, 960), (1366, 768), (1080, 1920)] {
            let (x, y, w, h) = part((497, 281), screen);
            assert!(x >= 0.0 && y >= 0.0 && x + w <= 497.0 && y + h <= 281.0 && w > 0.0 && h > 0.0);
            assert!((w / h - screen.0 as f64 / screen.1 as f64).abs() < 0.02, "{screen:?}");
        }
    }

    #[test]
    fn windows_that_fill_the_screen() {
        let screen = (0, 32, 1024, 568);
        assert!(!covers(screen, &[]));
        assert!(!covers(screen, &[(100, 100, 700, 400)]));
        // One tile, two of them with gaps, a maximized or a fullscreen window.
        assert!(covers(screen, &[(4, 36, 1016, 560)]));
        assert!(covers(screen, &[(4, 36, 504, 560), (512, 36, 508, 560)]));
        assert!(!covers(screen, &[(4, 36, 504, 560)]));
        assert!(covers(screen, &[(0, 0, 1024, 600)]));
    }

    #[test]
    fn long_lists_become_the_whole_picture() {
        let mut v = Vec::new();
        for i in 0..200 {
            add(&mut v, &[(i, 0, 1, 1)], (300, 100));
        }
        assert_eq!(v, [(0, 0, 300, 100)]);
    }
}
