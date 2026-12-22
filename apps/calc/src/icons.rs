//! The catalog glyphs lite-calc's tools use (LiteAura's Calc names).

use lite_ui::canvas::Canvas;
use lite_ui::icon;
use lite_ui::tiny_skia::Color;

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

catalog! {
    undo => "ui/undo",
    redo => "ui/redo",
    save => "ui/save",
    export => "ui/download",
    printer => "ui/printer",
    plus => "ui/plus",
    bold => "ui/bold",
    italic => "ui/italic",
    underline => "ui/underline",
    strike => "ui/strikethrough",
    ink => "ui/text-color",
    fill => "ui/paint-bucket",
    left => "ui/align-left",
    center => "ui/align-center",
    right => "ui/align-right",
    wrap => "ui/page-break",
    number => "ui/calculator",
    clear => "ui/clear-format",
    sort => "ui/swap-vertical",
    filter => "ui/filter",
    freeze => "ui/lock",
    chart => "ui/curves",
    borders => "ui/grid",
    chevron_down => "ui/chevron-down",
}
