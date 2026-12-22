//! `Cx::quit` from `App::tick` ends `run` at once, even when nothing else
//! would wake the loop. Needs a compositor: runs only with
//! `LITE_UI_WAYLAND_TESTS=1` inside a private headless sway
//! (`scripts/sway-headless.sh`), never in the live session.

use lite_ui::app::{self, App, Cx, Id, WindowSpec};
use lite_ui::Canvas;
use std::time::{Duration, Instant};

struct Quitter {
    at: Option<Instant>,
}

impl App for Quitter {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        cv.fill(lite_ui::rgba(20, 23, 32, 1.0));
    }
    fn configured(&mut self, _cx: &mut Cx<Self>, _id: Id, _w: u32, _h: u32) {
        // Well after the last configure, so no compositor event is on its way.
        self.at = Some(Instant::now() + Duration::from_millis(500));
    }
    fn wake_in(&self) -> Option<Duration> {
        self.at.map(|t| t.saturating_duration_since(Instant::now()))
    }
    fn tick(&mut self, cx: &mut Cx<Self>) {
        // A timer turn with nothing to paint: the loop would sleep without a timeout.
        if self.at.is_some_and(|t| Instant::now() >= t) {
            self.at = None;
            cx.quit();
        }
    }
}

#[test]
fn quit_from_tick_ends_the_loop() {
    if std::env::var("LITE_UI_WAYLAND_TESTS").as_deref() != Ok("1") {
        eprintln!("skipped: set LITE_UI_WAYLAND_TESTS=1 in a headless sway");
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(5));
        eprintln!("run() did not return 5 s after quit() in tick()");
        std::process::exit(1);
    });
    let t = Instant::now();
    app::run("lite-ui-test-quit", |cx: &mut Cx<Quitter>| {
        cx.open_window(WindowSpec { app_id: "lite-ui-test-quit", title: "quit".into(), size: (200, 120), min_size: (100, 60) });
        Quitter { at: None }
    });
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
}
