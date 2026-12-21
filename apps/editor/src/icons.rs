//! The icons the Editor draws: catalog glyphs (the names LiteAura's Editor
//! uses) as `IconFn`s for the toolbar and the menus.

use lite_ui::canvas::Canvas;
use lite_ui::icon;
use lite_ui::tiny_skia::Color;

pub use lite_ui::icons::{
    check, chevron_down, chevron_up, close, doc, download, eye, file, folder, history, list_ordered, pencil, plus, refresh, search, select_all,
};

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
    folder_open => "ui/folder-open",
    save => "ui/save",
    align_left => "ui/align-left",
    zoom_in => "ui/zoom-in",
    zoom_out => "ui/zoom-out",
}
