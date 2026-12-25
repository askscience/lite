//! The files of a message on screen: laid out once (their sizes and headers
//! read then, never while painting), drawn with [`lite_ui::attachments`], their
//! pictures made off the UI thread ([`lite_ui::thumbs`]).

use std::path::{Path, PathBuf};
use std::rc::Rc;

use lite_ui::attachments::{self, Chip, CARD_W, CHIP_H};
use lite_ui::filechooser::model::{file_icon, human_size};
use lite_ui::text::Text;
use lite_ui::thumbs::{self, Fit, Kind, Thumb, Want};
use lite_ui::{Canvas, R};

use crate::attach;

/// The largest picture alone in a message.
const LONE: (f32, f32) = (280.0, 210.0);
/// The tiles of several.
const TILE: f32 = 112.0;
/// The page of a PDF alone.
const PAGE: (f32, f32) = (132.0, 170.0);

struct Item {
    path: PathBuf,
    name: String,
    line: String,
    icon: &'static str,
    stamp: (i64, u64),
    tile: bool,
}

/// Where the files of one message go.
#[derive(Default)]
pub struct Files {
    items: Vec<Item>,
    rects: Vec<R>,
    pub height: f32,
}

impl Files {
    /// In a message: large. `right` sets the rows against the right edge.
    pub fn message(files: &[PathBuf], w: f32, right: bool) -> Files {
        let lone = files.len() == 1;
        Files::lay(files, w, right, |path, kind, stamp| match kind {
            _ if stamp == (0, 0) => None,
            Some(Kind::Picture) if lone => Some(thumbs::dimensions(path).map_or((TILE, TILE), |d| {
                let (w, h) = thumbs::contain(d, LONE.0.min(w), LONE.1);
                (w.max(CHIP_H), h.max(CHIP_H))
            })),
            Some(Kind::Picture) => Some((TILE, TILE)),
            Some(Kind::Pdf) if lone => Some(PAGE),
            _ => None,
        })
    }

    /// Over the box one writes in: small.
    pub fn composer(files: &[PathBuf], w: f32) -> Files {
        Files::lay(files, w, false, |_, kind, stamp| (stamp != (0, 0) && matches!(kind, Some(Kind::Picture | Kind::Pdf))).then_some((CHIP_H, CHIP_H)))
    }

    fn lay(files: &[PathBuf], w: f32, right: bool, tile: impl Fn(&Path, Option<Kind>, (i64, u64)) -> Option<(f32, f32)>) -> Files {
        let mut sizes = Vec::with_capacity(files.len());
        let items = files
            .iter()
            .map(|p| {
                let name = attach::name(p);
                let stamp = thumbs::stamp(p);
                let kind = thumbs::kind(&name);
                let size = tile(p, kind, stamp);
                sizes.push(size.unwrap_or((CARD_W, CHIP_H)));
                let line = if stamp == (0, 0) { String::new() } else { human_size(stamp.1) };
                Item { path: p.clone(), icon: file_icon(&name), line, stamp, tile: size.is_some(), name }
            })
            .collect();
        let (rects, height) = attachments::flow(&sizes, w, right);
        Files { items, rects, height }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The rects, moved to (`x`, `y`).
    pub fn rects(&self, x: f32, y: f32) -> impl Iterator<Item = R> + '_ {
        self.rects.iter().map(move |r| (r.0 + x, r.1 + y, r.2, r.3))
    }

    pub fn path(&self, i: usize) -> Option<&Path> {
        self.items.get(i).map(|i| i.path.as_path())
    }

    /// Draws them from (`x`, `y`). `hover(i)` is how much the pointer is on
    /// file `i`; `remove` the same for the button that takes it away, when
    /// there is one.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, (x, y): (f32, f32), thumb: &dyn Fn(&Want) -> Option<Rc<Thumb>>, hover: &dyn Fn(usize) -> f32, remove: Option<&dyn Fn(usize) -> f32>) {
        let scale = cv.scale();
        for (i, (item, r)) in self.items.iter().zip(self.rects(x, y)).enumerate() {
            if !cv.visible(r.0 - 6.0, r.1 - 6.0, r.2 + 12.0, r.3 + 12.0) {
                continue;
            }
            let pictured = item.stamp != (0, 0) && matches!(thumbs::kind(&item.name), Some(Kind::Picture | Kind::Pdf));
            let (tw, th, radius) = if item.tile { (r.2, r.3, attachments::RADIUS) } else { (r.3 - 12.0, r.3 - 12.0, 6.0) };
            let made = pictured.then(|| Want { path: item.path.clone(), stamp: item.stamp, w: (tw * scale).round() as u32, h: (th * scale).round() as u32, fit: Fit::Cover, radius: (radius * scale) as u32 }).and_then(|w| thumb(&w));
            let picture = match made.as_deref() {
                Some(Thumb::Picture(pm, _)) => Some(pm),
                _ => None,
            };
            let chip = Chip { name: &item.name, line: &item.line, icon: item.icon, picture, tile: item.tile, remove: remove.map(|f| f(i)) };
            attachments::paint(cv, text, r, &chip, hover(i));
        }
    }
}
