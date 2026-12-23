//! `lite-impress --widgets`: the "Recent presentations" desktop widget
//! ([`lite_office::widget`]); the big one shows the latest deck's cover.

use std::path::Path;

use lite_office::widget::{self, Kind, PREVIEW_W};
use lite_ui::canvas::Canvas;
use lite_ui::icon;
use lite_ui::text::Text;
use lite_ui::tiny_skia::{Color, Pixmap};

use crate::doc::{self, Doc};
use crate::{pdf, stage, APP, STORE};

fn app_icon(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    icon::draw(cv, "apps/impress", cx, cy, s, c);
}

pub fn first_page(path: &Path) -> Option<Pixmap> {
    let d = Doc::opened(doc::load(std::fs::read(path).ok()?).ok()?, None, "");
    pdf::draw(&d.st, &d.pictures, 0, PREVIEW_W as u32, &mut stage::Stage::default(), &mut Text::new())
}

pub fn run() {
    widget::run(Kind { app: APP, store: STORE, icon: app_icon, hue: lite_ui::widget::Hue::Orange, slide: true, empty: "plugin.impress.widget.empty", first_page });
}
