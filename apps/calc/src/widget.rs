//! `lite-calc --widgets`: the "Recent spreadsheets" desktop widget
//! ([`lite_office::widget`]); the big one shows the first cells of the latest.

use std::path::Path;

use lite_office::widget::{self, Kind, PREVIEW_W};
use lite_ui::canvas::{fill_rect, Canvas};
use lite_ui::icon;
use lite_ui::media::Shape;
use lite_ui::tint::Tint;
use lite_ui::text::{Text, Weight};
use lite_ui::tiny_skia::{Color, Pixmap};

use crate::doc::{self, Doc};
use crate::view::hex;
use crate::{APP, STORE};

fn app_icon(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    icon::draw(cv, "apps/calc", cx, cy, s, c);
}

/// The first 5 columns by 9 rows of the sheet it was left on, on paper.
pub fn first_page(path: &Path) -> Option<Pixmap> {
    let l = doc::load(&path.file_name()?.to_string_lossy(), std::fs::read(path).ok()?).ok()?;
    let mut d = Doc::opened(l, None, "", crate::locale());
    let (rows, cols, h) = (9usize, 5usize, 34.0);
    let (w, high) = (PREVIEW_W, rows as f32 * h);
    let mut pm = Pixmap::new(w as u32, high as u32)?;
    pm.fill(Color::WHITE);
    let mut cv = Canvas::new(pm.as_mut(), 0, 0, w as u32, high as u32);
    let mut text = Text::new();
    let (line, ink) = (Color::from_rgba8(222, 224, 230, 255), Color::from_rgba8(30, 32, 38, 255));
    let cw = w / cols as f32;
    for r in 0..rows {
        fill_rect(&mut cv, 0.0, (r as f32 + 1.0) * h - 1.0, w, 1.0, line);
        for c in 0..cols {
            fill_rect(&mut cv, ((c as f32 + 1.0) * cw).round() - 1.0, 0.0, 1.0, high, line);
            if r as u32 >= d.sheet().rows || c as u32 >= d.sheet().cols {
                continue;
            }
            let s = d.shown(r, c);
            let fill = s.look.as_ref().and_then(|l| hex(&l.fill));
            if let Some(f) = fill {
                fill_rect(&mut cv, (c as f32 * cw).round(), r as f32 * h, cw, h - 1.0, f);
            }
            let ink = s.look.as_ref().and_then(|l| hex(&l.color)).unwrap_or(ink);
            let bold = if s.look.as_ref().is_some_and(|l| l.b) { Weight::Medium } else { Weight::Regular };
            let _page = lite_ui::theme::unscaled();
            let tw = text.width(&s.text, 16.0, bold).min(cw - 14.0);
            let x = if s.align == 2 { (c as f32 + 1.0) * cw - 7.0 - tw } else { c as f32 * cw + 7.0 };
            text.draw_fit(&mut cv, &s.text, x, (r as f32 + 0.5) * h + 6.0, 16.0, bold, ink, cw - 14.0);
        }
    }
    Some(pm)
}

/// What this app is, for its widget and its start page.
pub const KIND: Kind = Kind {
    app: APP,
    store: STORE,
    icon: app_icon,
    glyph: "apps/calc",
    hue: lite_ui::widget::Hue::Green,
    tint: Tint::new(155.0, 0.045),
    slide: false,
    shape: Shape::Wide,
    title: "plugin.calc.widget.recent.name",
    empty: "plugin.calc.widget.empty",
    first_page,
};

pub fn run() {
    widget::run(KIND);
}
