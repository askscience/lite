//! `App::configured` is called when only the full-screen state changes: a
//! tiled window under a compositor that draws the frame (SwayFX, no margin)
//! keeps its size when it goes full screen. Needs a compositor: runs only
//! with `LITE_UI_WAYLAND_TESTS=1` inside a private headless sway
//! (`scripts/sway-headless.sh`, whose windows tile), never in the live session.

use lite_ui::app::{self, App, Cx, Id, WindowSpec};
use lite_ui::Canvas;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Full {
    seen: Arc<Mutex<Vec<(bool, u32, u32)>>>,
}

impl App for Full {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        cv.fill(lite_ui::rgba(20, 23, 32, 1.0));
    }
    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        let full = cx.is_fullscreen(id);
        let mut seen = self.seen.lock().unwrap();
        seen.push((full, w, h));
        if full {
            cx.quit();
        } else if seen.len() > 1 || w > 200 {
            // Tiled (the first configure may still carry the asked size).
            cx.set_fullscreen(id, true);
        }
    }
}

#[test]
fn full_screen_alone_reaches_configured() {
    if std::env::var("LITE_UI_WAYLAND_TESTS").as_deref() != Ok("1") {
        eprintln!("skipped: set LITE_UI_WAYLAND_TESTS=1 in a headless sway");
        return;
    }
    // The compositor draws the frame: no margin, so full screen keeps the size.
    std::env::set_var("LITE_COMPOSITOR", "swayfx");
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(5));
        eprintln!("configured() never saw the window full screen");
        std::process::exit(1);
    });
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    app::run("lite-ui-test-full", move |cx: &mut Cx<Full>| {
        cx.open_window(WindowSpec { app_id: "lite-ui-test-full", title: "full".into(), size: (200, 120), min_size: (100, 60) });
        Full { seen: s2 }
    });
    let seen = seen.lock().unwrap();
    assert!(seen.first().is_some_and(|s| !s.0), "{seen:?}");
    let (last, before) = (seen[seen.len() - 1], seen[seen.len() - 2]);
    assert!(last.0 && !before.0, "{seen:?}");
    // Same size as tiled: only the state changed.
    assert_eq!((last.1, last.2), (before.1, before.2), "{seen:?}");
}
