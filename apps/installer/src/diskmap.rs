//! A disk as a bar: one part per partition or free space, as wide as its share,
//! with handles on the boundaries that can be moved.
//!
//! ```ignore
//! map.layout(r, &parts);
//! map.paint(cv, &mut text, &parts, fx_handle);
//! match map.hit(x, y) { Some(MapHit::Handle(i)) => .., Some(MapHit::Part(i)) => .., None => {} }
//! // while dragging: delta_bytes = dx as f64 * map.per_px()
//! ```

use lite_ui::access::{self, Info};
use lite_ui::tiny_skia::Color;

use lite_ui::canvas::{fill_ring, fill_rrect, Canvas};
use lite_ui::geom::{inside, R};
use lite_ui::text::{Text, Weight};
use lite_ui::theme;

/// Height of the bar.
pub const H: f32 = 44.0;
/// The least a part is drawn with, so that a small one is still seen and pressed.
const MIN_W: f32 = 8.0;
const GAP: f32 = 2.0;
const LABEL: f32 = 12.0;
const GRAB: f32 = 22.0;

/// What a part of the disk is drawn like.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    /// Stays as it is.
    Kept,
    /// Will be made.
    New,
    /// Will be made, the other shade of two neighbours.
    NewAlt,
    /// Will be erased.
    Erased,
    /// No partition.
    Free,
}

#[derive(Clone, Debug)]
pub struct Part {
    pub size: u64,
    pub look: Look,
    /// Written on it when it fits.
    pub label: String,
    /// Its right edge can be dragged.
    pub handle: bool,
    pub selected: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MapHit {
    Part(usize),
    Handle(usize),
}

#[derive(Clone, Debug, Default)]
pub struct DiskMap {
    pub parts: Vec<R>,
    pub handles: Vec<(R, usize)>,
    per_px: f64,
}

/// The fill of a part and the ink on it.
pub fn colors(look: Look) -> (Color, Color) {
    let th = theme::current();
    match look {
        Look::Kept => (th.color("palette.soft2"), th.color("palette.text")),
        Look::New => (th.color("palette.accent"), th.color("palette.on_accent")),
        Look::NewAlt => (th.color("palette.key"), th.color("palette.on_key")),
        Look::Erased => (th.color("palette.danger"), th.color("palette.on_accent")),
        Look::Free => (th.color("palette.soft"), th.color("palette.muted")),
    }
}

impl DiskMap {
    pub fn layout(&mut self, (x, y, w, h): R, parts: &[Part]) {
        self.parts.clear();
        self.handles.clear();
        let total: f64 = parts.iter().map(|p| p.size as f64).sum::<f64>().max(1.0);
        let gaps = GAP * parts.len().saturating_sub(1) as f32;
        let room = (w - gaps).max(1.0);
        // Parts too small for their share get the least width; the rest share what is left.
        let small = |p: &Part| (p.size as f64 / total) as f32 * room < MIN_W;
        let fixed = parts.iter().filter(|p| small(p)).count() as f32 * MIN_W;
        let large: f64 = parts.iter().filter(|p| !small(p)).map(|p| p.size as f64).sum::<f64>().max(1.0);
        let spread = (room - fixed).max(1.0);
        self.per_px = large / spread as f64;
        let mut at = x;
        for (i, p) in parts.iter().enumerate() {
            let width = if small(p) { MIN_W } else { (p.size as f64 / large) as f32 * spread };
            self.parts.push((at, y, width, h));
            if p.handle {
                let edge = (at + width + GAP / 2.0).min(x + w - 2.0);
                self.handles.push(((edge - GRAB / 2.0, y - 4.0, GRAB, h + 8.0), i));
            }
            at += width + GAP;
        }
    }

    /// Bytes a pixel stands for, to turn a drag into a size.
    pub fn per_px(&self) -> f64 {
        self.per_px
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<MapHit> {
        // Two handles may overlap: the nearer one.
        let near = |r: R| (r.0 + r.2 / 2.0 - x).abs();
        if let Some(&(_, i)) = self.handles.iter().filter(|(r, _)| inside(*r, x, y)).min_by(|a, b| near(a.0).total_cmp(&near(b.0))) {
            return Some(MapHit::Handle(i));
        }
        self.parts.iter().position(|r| inside(*r, x, y)).map(MapHit::Part)
    }

    /// `active`: the handle being moved or chosen.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, parts: &[Part], active: Option<usize>) {
        let th = theme::current();
        let radius = th.num("style.control_radius").min(8.0);
        for (p, &r) in parts.iter().zip(&self.parts) {
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            access::add(cv, r, || Info::button(&p.label));
            let (fill, ink) = colors(p.look);
            let round = radius.min(r.2 / 2.0);
            fill_rrect(cv, r.0, r.1, r.2, r.3, round, fill);
            if p.selected {
                // A ring around it: the fill may be see-through.
                fill_ring(cv, (r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0, round + 2.0), (r.0, r.1, r.2, r.3, round), th.color("palette.text"));
            }
            if text.width(&p.label, LABEL, Weight::Medium) + 12.0 <= r.2 {
                text.draw_center(cv, &p.label, r.0 + r.2 / 2.0, (r.1 + r.3 / 2.0 + LABEL * 0.36).round(), LABEL, Weight::Medium, ink);
            }
        }
        for &(r, i) in &self.handles {
            let mx = (r.0 + r.2 / 2.0).round();
            // The one the arrow keys move is larger: any color may lie beside it.
            let (w, y) = if active == Some(i) { (10.0, 4.0) } else { (6.0, 8.0) };
            fill_rrect(cv, mx - w / 2.0, r.1 + y, w, r.3 - 2.0 * y, w / 2.0, th.color("palette.text"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(size: u64, handle: bool) -> Part {
        Part { size, look: Look::Kept, label: String::new(), handle, selected: false }
    }

    #[test]
    fn small_parts_stay_pressable_and_the_bar_is_filled() {
        let parts = [part(1, true), part(499, false), part(500, false)];
        let mut map = DiskMap::default();
        map.layout((10.0, 0.0, 204.0, H), &parts);
        assert_eq!(map.parts[0].2, MIN_W);
        let end = map.parts[2].0 + map.parts[2].2;
        assert!((end - 214.0).abs() < 0.5, "{end}");
        assert_eq!(map.hit(map.handles[0].0 .0 + GRAB / 2.0, 10.0), Some(MapHit::Handle(0)));
        assert_eq!(map.hit(200.0, 10.0), Some(MapHit::Part(2)));
    }
}
