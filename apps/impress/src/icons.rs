//! The catalog glyphs lite-impress's tools use (LiteAura's Impress names).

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
    present => "ui/present",
    insert => "ui/shape",
    export => "ui/download",
    printer => "ui/printer",
    file => "ui/file",
    plus => "ui/plus",
    minus => "ui/minus",
    copy => "ui/copy",
    trash => "ui/trash",
    notes => "ui/subtitles",
    reveal => "ui/list",
    bold => "ui/bold",
    italic => "ui/italic",
    underline => "ui/underline",
    numbers => "ui/list-ordered",
    indent => "ui/indent",
    outdent => "ui/outdent",
    left => "ui/align-left",
    center => "ui/align-center",
    right => "ui/align-right",
    middle => "ui/swap-vertical",
    ink => "ui/text-color",
    fill => "ui/paint-bucket",
    stroke => "ui/stroke",
    front => "ui/chevron-up",
    back => "ui/chevron-down",
    behind => "ui/layers",
    place => "ui/image",
    fit => "ui/expand",
    header => "ui/heading",
    row_add => "ui/plus",
    row_del => "ui/minus",
    all => "ui/check",
    hidden => "ui/close",
}
