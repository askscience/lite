//! `lite-word --widgets`: the "Recent documents" desktop widget
//! ([`lite_office::widget`]); the big one shows the latest document's first page.

use std::path::Path;
use std::sync::Arc;

use lite_office::widget::{self, Kind, PREVIEW_W};
use lite_ui::canvas::Canvas;
use lite_ui::icon;
use lite_ui::media::Shape;
use lite_ui::tint::Tint;
use lite_ui::tiny_skia::{Color, Pixmap};

use crate::doc::{self, Doc};
use crate::pagepaint::Painter;
use crate::{APP, STORE};

fn app_icon(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    icon::draw(cv, "apps/word", cx, cy, s, c);
}

pub fn first_page(path: &Path) -> Option<Pixmap> {
    let l = doc::load(&path.file_name()?.to_string_lossy(), std::fs::read(path).ok()?).ok()?;
    let d = Doc::opened(l, None, "").snap().finished();
    let lay = Arc::new(wordcraft_layout::layout(&d, &mut wordcraft_layout::LayoutCache::new(), &wordcraft_layout::LayoutOptions::default()));
    let p = lay.pages.first()?;
    let (w, h) = (PREVIEW_W, (PREVIEW_W * p.h / p.w.max(1.0)).min(2000.0).round());
    let mut pm = Pixmap::new(w as u32, h as u32)?;
    pm.fill(Color::WHITE);
    let mut cv = Canvas::new(pm.as_mut(), 0, 0, w as u32, h as u32);
    let r = (0.0, 0.0, w, h);
    Painter::default().paint(&mut cv, &d, &lay, 0, r, r);
    Some(pm)
}

/// What this app is, for its widget and its start page.
pub const KIND: Kind = Kind {
    app: APP,
    store: STORE,
    icon: app_icon,
    glyph: "apps/word",
    hue: lite_ui::widget::Hue::Blue,
    tint: Tint::new(255.0, 0.05),
    slide: false,
    shape: Shape::Square,
    title: "plugin.word.widget.recent.name",
    empty: "plugin.word.widget.empty",
    first_page,
};

pub fn run() {
    widget::run(KIND);
}
