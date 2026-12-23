//! The catalog glyphs lite-word's tools use (LiteAura's Word names).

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
    eye => "ui/eye",
    search => "ui/search",
    comment => "ui/message-circle",
    outline => "ui/list",
    design => "ui/palette",
    ai => "ui/brain",
    export => "ui/download",
    printer => "ui/printer",
    save => "ui/save",
    plus => "ui/plus",
    bold => "ui/bold",
    italic => "ui/italic",
    underline => "ui/underline",
    strike => "ui/strikethrough",
    ink => "ui/text-color",
    highlight => "ui/highlight",
    left => "ui/align-left",
    center => "ui/align-center",
    right => "ui/align-right",
    justify => "ui/align-justify",
    bullets => "ui/list",
    numbers => "ui/list-ordered",
    indent => "ui/indent",
    outdent => "ui/outdent",
    link => "ui/link",
    image => "ui/image",
    table => "ui/grid",
    page_break => "ui/page-break",
    note => "ui/subtitles",
    clear => "ui/clear-format",
    trash => "ui/trash",
    chevron_up => "ui/chevron-up",
    chevron_down => "ui/chevron-down",
    close => "ui/close",
    check => "ui/check",
    reply => "ui/reply",
    pencil => "ui/pencil",
    word => "ui/type",
    case => "ui/heading",
    replace => "ui/swap-vertical",
    row_add => "ui/insert",
    row_del => "ui/minus",
}
