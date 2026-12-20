//! Editorial pieces: section headings, hairlines between rows and the two-line
//! text of a hairline row (a title over a muted line). LiteAura: `editorial.js`
//! (`eyebrow`, `hairlineList`, `hairlineRow`).
//!
//! ```ignore
//! editorial::eyebrow(cv, &mut text, x, y, "TODAY", None);
//! editorial::two_lines(cv, &mut text, x, r.1, r.3, &title, &sub, fg, max_w);
//! editorial::hairline(cv, r.0, r.1 + r.3 - 0.5, r.2);
//! editorial::large_title(cv, &mut text, x, baseline, w, "December", "2026");
//! ```

use resvg::tiny_skia::Color;

use crate::canvas::{fill_rect, Canvas};
use crate::text::{Text, Weight};
use crate::theme;

/// Title size of [`two_lines`].
pub const TITLE: f32 = 14.5;
/// Size of the muted line of [`two_lines`].
pub const SUB: f32 = 12.5;

/// A section heading in small monospace letters, baseline at `y`, in `color`
/// (the muted text color when `None`).
pub fn eyebrow(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, label: &str, color: Option<Color>) {
    let c = color.unwrap_or_else(|| theme::current().color("palette.muted"));
    text.draw(cv, label, x, y, 10.5, Weight::Mono, c);
}

/// A one pixel separator line.
pub fn hairline(cv: &mut Canvas, x: f32, y: f32, w: f32) {
    fill_rect(cv, x, y.round(), w, 1.0, theme::current().color("control.separator"));
}

/// A title over a muted line, centered in the band `top..top + h`, both cut to
/// `max`. With `sub` empty, the title alone is centered.
#[allow(clippy::too_many_arguments)]
pub fn two_lines(cv: &mut Canvas, text: &mut Text, x: f32, top: f32, h: f32, title: &str, sub: &str, title_color: Color, max: f32) {
    let cy = top + h / 2.0;
    if sub.is_empty() {
        text.draw_fit(cv, title, x, (cy + TITLE * 0.36).round(), TITLE, Weight::Medium, title_color, max);
        return;
    }
    text.draw_fit(cv, title, x, (cy - 2.0).round(), TITLE, Weight::Medium, title_color, max);
    text.draw_fit(cv, sub, x, (cy + 15.0).round(), SUB, Weight::Regular, theme::current().color("palette.muted"), max);
}

/// Text size of [`large_title`] (LiteAura `ui-large-title-text`).
pub const LARGE_TITLE: f32 = 34.0;
/// Height of a large title band: 10 px over it, 12 under (LiteAura's padding).
pub const LARGE_TITLE_H: f32 = 10.0 + LARGE_TITLE + 12.0;

/// A large title (LiteAura `largeTitle`): the title at 34 px with its meta line
/// after it on the same baseline (small monospace capitals, pass it
/// upper-cased), both cut to `w`. Returns the end x of the title.
#[allow(clippy::too_many_arguments)]
pub fn large_title(cv: &mut Canvas, text: &mut Text, x: f32, baseline: f32, w: f32, title: &str, meta: &str) -> f32 {
    let th = theme::current();
    let meta_w = if meta.is_empty() { 0.0 } else { text.width(meta, 10.5, Weight::Mono) + 12.0 };
    let end = text.draw_fit(cv, title, x, baseline, LARGE_TITLE, Weight::Medium, th.color("palette.text"), (w - meta_w).max(0.0));
    if !meta.is_empty() {
        text.draw_fit(cv, meta, end + 12.0, baseline, 10.5, Weight::Mono, th.color("palette.muted"), (x + w - end - 12.0).max(0.0));
    }
    end
}
