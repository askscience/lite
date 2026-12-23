//! A deck as a PDF (LiteAura's `web/pdf.js`): each slide drawn by the stage's own
//! painter at 1920 x 1080 and set as a page of its own, 13.33 x 7.5 inches.

use lite_impress_core::model::{PAGE_H, PAGE_W};
use lite_office::pdf::Pdf;
use lite_ui::canvas::Canvas;
use lite_ui::text::Text;
use lite_ui::tiny_skia::Pixmap;

use crate::doc::{Pictures, State};
use crate::stage::{self, Show, Stage};

const W: u32 = 1920;

/// Slide `i` drawn `w` pixels wide.
pub fn draw(st: &State, pictures: &Pictures, i: usize, w: u32, stage: &mut Stage, text: &mut Text) -> Option<Pixmap> {
    let h = (w as f64 * PAGE_H / PAGE_W).round() as u32;
    let mut pm = Pixmap::new(w, h)?;
    let mut cv = Canvas::new(pm.as_mut(), 0, 0, w, h);
    stage.paint(&mut cv, text, st.slides.get(i)?, &st.theme, pictures, (0.0, 0.0, w as f32, h as f32), &Show::default());
    Some(pm)
}

pub fn write(st: &State, pictures: &Pictures, title: &str) -> Result<Vec<u8>, String> {
    let mut out = Pdf::new(title);
    let (mut stage, mut text) = (stage::Stage::default(), Text::new());
    for i in 0..st.slides.len() {
        out.page(&draw(st, pictures, i, W, &mut stage, &mut text).ok_or("no memory for a page")?, 960.0, 540.0)?;
    }
    Ok(out.finish())
}
