//! The thread with things on it, as a picture: `cargo run --example thread -- out.png [frames]`.

use lite_ui::thread::{Body, Head, Row, Side, Thread};
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{theme, Canvas, Text};

fn main() {
    let mut args = std::env::args().skip(1);
    let out = args.next().unwrap_or_else(|| "thread.png".into());
    let frames: usize = args.next().and_then(|n| n.parse().ok()).unwrap_or(400);
    let row = |key: &str, color: &str, icon: &'static str, name: &str, time: &str, side: Side| Row { key: key.into(), color: theme::parse_hex(color).unwrap(), icon, name: name.into(), time: time.into(), side, ..Default::default() };
    let mut rows = vec![
        row("note", "#ffbf66", "apps/notes", "Trip to Lisbon", "08:40", Side::Past),
        row("house", "#a4b6d8", "apps/files", "38 files, House plans", "10:05", Side::Past),
        row("photos", "#ff9dbb", "apps/photos", "94 photos, Site", "11:30", Side::Past),
        row("mail", "#74d3f5", "apps/mail", "Quote for the terrace", "14:50", Side::Past),
        row("music", "#8be36f", "apps/music", "A name that is much too long to stand on one line only", "Now", Side::Now),
        row("call", "#6fe39a", "apps/tasks", "Call the surveyor", "18:00", Side::Next),
        row("dinner", "#82acff", "apps/calendar", "Dinner at Marta's", "20:30", Side::Next),
    ];
    rows[1].amount = 0.5;
    rows[2].amount = 1.0;
    rows[4].note = "Playing on this computer".into();
    rows[4].body = Body::Actions(vec!["Reply".into(), "Later".into()]);
    let (w, h, scale) = (470u32, 712u32, 2u32);
    let mut t = Thread::new();
    t.resize(w as f32, h as f32);
    t.set(rows, None, None);
    t.set_head(Head { big: "Now".into(), small: "Tuesday 29 December".into(), aside: "Lisbon".into(), ..Default::default() });
    for _ in 0..frames {
        t.tick(1.0 / 60.0);
    }
    let mut text = Text::new();
    let mut pm = Pixmap::new(w * scale, h * scale).unwrap();
    let at = std::time::Instant::now();
    for _ in 0..20 {
        t.paint(&mut Canvas::scaled(pm.as_mut(), 0, 0, w, h, scale as f32), &mut text);
    }
    println!("{:.2} ms a whole picture", at.elapsed().as_secs_f32() * 50.0);
    pm.save_png(out).unwrap();
}
