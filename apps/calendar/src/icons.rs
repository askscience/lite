//! The icons lite-calendar draws: glyphs of the icon library (`lite_ui::icon`),
//! by the names LiteAura's Calendar uses. Each one has the `IconFn` shape, for
//! the controls that take an icon.

use lite_ui::tiny_skia::Color;
use lite_ui::{icon, Canvas};

pub use lite_ui::icons::{
    calendar, check, chevron_down, chevron_left, chevron_right, close, download, grid, history, layers, list, network, pencil,
    plus, refresh, trash, upload,
};

/// The week view's time grid (`ui/arranger`).
pub fn arranger(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    icon::draw(cv, "ui/arranger", cx, cy, s, color);
}

/// A recurring event (`ui/loop`).
pub use lite_ui::icons::loop_arrows as repeat;
