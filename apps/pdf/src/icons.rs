//! The icons lite-pdf draws: catalog glyphs (the names LiteAura's PDF window
//! uses) as `IconFn`s for the toolbars and the menus.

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
    doc => "ui/doc",
    printer => "ui/printer",
    grid => "ui/grid",
    chevron_left => "ui/chevron-left",
    chevron_right => "ui/chevron-right",
    chevron_up => "ui/chevron-up",
    chevron_down => "ui/chevron-down",
    zoom_in => "ui/zoom-in",
    zoom_out => "ui/zoom-out",
    search => "ui/search",
    comment => "ui/message-circle",
    text_box => "ui/type",
    draw => "ui/pencil",
    shape => "ui/marquee-rect",
    oval => "ui/marquee-ellipse",
    link => "ui/link",
    undo => "ui/undo",
    redo => "ui/redo",
    save => "ui/save",
    download => "ui/download",
    folder_open => "ui/folder-open",
    check => "ui/check",
    close => "ui/close",
    highlight => "ui/highlight",
    underline => "ui/underline",
    strike => "ui/strikethrough",
    copy => "ui/copy",
    pencil => "ui/pencil",
    reply => "ui/reply",
    trash => "ui/trash",
    list => "ui/list",
    app => "apps/pdf",
    warning => "ui/warning",
}
