//! The icons lite-reader draws: catalog glyphs (the names LiteAura's Reader
//! window uses) as `IconFn`s for the bars, tabs and menus.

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
    app => "apps/reader",
    grid => "ui/grid",
    eye => "ui/eye",
    check => "ui/check",
    scientific => "ui/scientific",
    upload => "ui/upload",
    refresh => "ui/refresh",
    list => "ui/list",
    search => "ui/search",
    pin => "ui/pin",
    highlight => "ui/highlight",
    type_ => "ui/type",
    assistant => "ui/message-circle",
    file => "ui/file",
    monitor => "ui/monitor",
    brightness => "ui/brightness",
    sepia => "ui/sepia",
    contrast => "ui/contrast",
    minus => "ui/minus",
    plus => "ui/plus",
    doc => "ui/doc",
    align_justify => "ui/align-justify",
    align_left => "ui/align-left",
    close => "ui/close",
    trash => "ui/trash",
    pencil => "ui/pencil",
    copy => "ui/copy",
    download => "ui/download",
    arrow_left => "ui/arrow-left",
    chevron_down => "ui/chevron-down",
}
