//! A window to drag a file out of, for drag and drop tests in a headless sway:
//! `cargo run -p lite-ui --example drag -- FILE...` then press on it and move.

use std::path::PathBuf;

use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::dnd::Dropped;
use lite_ui::Canvas;

struct Drag(Vec<PathBuf>);

impl App for Drag {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        lite_ui::canvas::fill_rect(cv, 0.0, 0.0, w, h, lite_ui::rgba(60, 90, 160, 1.0));
    }
    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if let Pointer::Press { button: BTN_LEFT, .. } = ev {
            eprintln!("drag started: {}", cx.drag_files(id, self.0.clone()));
        }
    }
    fn takes_drops(&self) -> bool {
        true
    }
    fn drag_over(&mut self, _: &mut Cx<Self>, _: Id, at: Option<(f32, f32)>, _: bool) -> bool {
        at.is_some()
    }
    fn dropped(&mut self, _: &mut Cx<Self>, _: Id, at: (f32, f32), what: Dropped) {
        eprintln!("dropped at {at:?}: {what:?}");
    }
}

fn main() {
    let files = std::env::args().skip(1).map(PathBuf::from).collect();
    app::run("drag-example", |cx: &mut Cx<Drag>| {
        cx.open_window(WindowSpec { app_id: "drag-example", title: "Drag".into(), size: (200, 160), min_size: (100, 100) });
        Drag(files)
    });
}
