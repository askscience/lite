//! The slides of a deck as they are edited, and the formats a deck is kept in.

use std::collections::HashMap;
use std::sync::Arc;

use lite_impress_core::foreign::{Design, NEW};
use lite_impress_core::model::{self, DeckSlide};
use lite_impress_core::package::Picture;

use crate::foreign;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Odp,
    Pptx,
    Pdf,
}

impl Format {
    pub fn of(ext: &str) -> Option<Format> {
        Some(match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "odp" => Format::Odp,
            "pptx" | "powerpoint" => Format::Pptx,
            "pdf" => Format::Pdf,
            _ => return None,
        })
    }
    pub fn ext(self) -> &'static str {
        match self {
            Format::Odp => "odp",
            Format::Pptx => "pptx",
            Format::Pdf => "pdf",
        }
    }
}

pub type Pictures = HashMap<String, Picture>;

/// What undo keeps: the slides are text and references, pictures are shared.
#[derive(Clone)]
pub struct State {
    pub theme: String,
    pub slides: Vec<DeckSlide>,
    /// What the slides of another program's deck stand on.
    pub design: Option<Arc<Design>>,
}

impl PartialEq for State {
    fn eq(&self, o: &State) -> bool {
        // The design is what the file has: it does not change.
        self.theme == o.theme && self.slides == o.slides && self.design.is_some() == o.design.is_some()
    }
}

impl State {
    /// An empty slide on a layout of another program's deck.
    pub fn new_slide(&self, look: usize) -> DeckSlide {
        let mut s = foreign::blank(NEW, look);
        if let Some(l) = self.design.as_ref().and_then(|d| d.looks.get(look)) {
            s.elements = l.holders.clone();
            s.elements.iter_mut().for_each(|e| e.id = model::new_element_id());
        }
        s
    }

    /// The size of the page, in its own units.
    pub fn page(&self) -> (f64, f64) {
        (model::PAGE_W, self.design.as_ref().map_or(model::PAGE_H, |d| d.height))
    }

    /// The largest rectangle with the shape of the page in `w` by `h`, in the middle.
    pub fn room(&self, w: f32, h: f32) -> (f32, f32, f32, f32) {
        let page = self.page();
        let k = f64::from(w / page.0 as f32).min(f64::from(h) / page.1).max(0.05);
        let (sw, sh) = (((k * page.0) as f32).floor(), ((k * page.1) as f32).floor());
        (((w - sw) / 2.0).floor(), ((h - sh) / 2.0).floor(), sw, sh)
    }
}

/// The text of a layout field, one paragraph or bullet a line.
pub fn field(s: &DeckSlide, name: &str) -> String {
    let b = &s.base;
    match name {
        "title" => b.title.clone(),
        "subtitle" => b.subtitle.clone(),
        "body" => b.body.clone(),
        "attribution" => b.attribution.clone(),
        "bullets" => b.bullets.join("\n"),
        "columns.0" | "columns.1" => b.columns.get(usize::from(name.ends_with('1'))).map(|c| c.join("\n")).unwrap_or_default(),
        _ => String::new(),
    }
}
