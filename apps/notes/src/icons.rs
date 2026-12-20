//! The icons Notes draws: catalog glyphs from the icon library (the names
//! LiteAura's Notes plugin uses), as `IconFn`s for the toolbars. Only the
//! sidebar's three lines are drawn with paths: the catalog has no such glyph.

use lite_ui::canvas::{paint, Canvas};
use lite_ui::icon;
use lite_ui::tiny_skia::{Color, LineCap, PathBuilder, Stroke, Transform};

pub use lite_ui::icons::{archive, doc, download, expand, eye, link, palette, pencil, pin, search, trash, undo};

macro_rules! catalog {
    ($($f:ident => $name:literal,)*) => {
        $(
            #[doc = concat!("`", $name, "`")]
            pub fn $f(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
                icon::draw(cv, $name, cx, cy, s, color);
            }
        )*
    };
}

// The formatting row, as in LiteAura's editor.
catalog! {
    heading => "ui/heading",
    bold => "ui/bold",
    italic => "ui/italic",
    strike => "ui/strikethrough",
    checklist => "ui/check",
    bullets => "ui/list",
    numbers => "ui/list-ordered",
    quote => "ui/indent",
    code => "ui/type",
}

/// Three lines (the sidebar). Hand-drawn: the catalog has no menu glyph.
pub fn menu(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let mut pb = PathBuilder::new();
    for k in -1..=1 {
        let y = cy + k as f32 * s * 0.22;
        pb.move_to(cx - s * 0.3, y);
        pb.line_to(cx + s * 0.3, y);
    }
    if let Some(path) = pb.finish() {
        let st = Stroke { width: (s * 0.08).max(1.3), line_cap: LineCap::Round, ..Stroke::default() };
        cv.stroke_path(&path, &paint(color), &st, Transform::identity(), None);
    }
}
