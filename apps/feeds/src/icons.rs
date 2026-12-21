//! The icons lite-feeds draws: glyphs of the icon library by the names
//! LiteAura's Feeds uses, as `IconFn`s (the shape lite-ui's toolbars take).

use lite_ui::tiny_skia::Color;
use lite_ui::Canvas;

pub use lite_ui::icons::{
    check, chevron_down, chevron_right, close, doc, download, eye, link, list_ordered, minus, play, plus, refresh, search, settings, star, stop,
    upload, warning,
};

/// News feeds (`ui/broadcast`).
pub fn broadcast(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    lite_ui::icon::draw(cv, "ui/broadcast", x, y, s, c);
}

/// Podcasts (`ui/mic`).
pub fn mic(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    lite_ui::icon::draw(cv, "ui/mic", x, y, s, c);
}
