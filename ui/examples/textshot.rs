//! Renders text samples to a PNG, to compare text settings:
//! `cargo run --release --example textshot -p lite-ui -- out.png [scale]`
//! (`LITE_UI_TEXT_PLAIN=1` draws without the contrast curve and grid snapping).

use lite_ui::canvas::fill_rect;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{rgba, Canvas, Text, Weight};

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "textshot.png".into());
    let k: f32 = std::env::args().nth(2).and_then(|v| v.parse().ok()).unwrap_or(1.0);
    let (w, h) = (520u32, 340u32);
    let mut pm = Pixmap::new((w as f32 * k) as u32, (h as f32 * k) as u32).expect("pixmap");
    let mut text = Text::new();
    {
        let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, w, h, k);
        fill_rect(&mut cv, 0.0, 0.0, 260.0, h as f32, rgba(20, 23, 32, 1.0));
        fill_rect(&mut cv, 260.0, 0.0, 260.0, h as f32, rgba(245, 246, 248, 1.0));
        let sample = "Your music Radio 12:34";
        let mut y = 20.0;
        for (size, wt) in [(11.0, Weight::Regular), (12.0, Weight::Regular), (13.0, Weight::Regular), (13.0, Weight::Medium), (14.0, Weight::Regular), (15.0, Weight::Medium), (16.0, Weight::Regular), (20.0, Weight::Medium)] {
            text.draw(&mut cv, sample, 8.0, y, size, wt, rgba(232, 235, 242, 1.0));
            text.draw(&mut cv, sample, 268.0, y, size, wt, rgba(20, 23, 32, 1.0));
            text.draw(&mut cv, "muted secondary text", 8.0, y + size + 4.0, size, wt, rgba(160, 167, 182, 1.0));
            text.draw(&mut cv, "muted secondary text", 268.0, y + size + 4.0, size, wt, rgba(90, 96, 110, 1.0));
            y += size * 2.0 + 12.0;
        }
    }
    pm.save_png(&out).expect("png");
}
