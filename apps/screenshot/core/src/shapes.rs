//! The editor's gesture rules (LiteAura's `web/shapes.js`, in Rust): the
//! tools, the colours, stroke sizes scaled to the shot, and the item a
//! finished drag makes. The numbers match [`crate::render`], so the editor
//! shows what Copy and Save export.

use serde_json::{json, Value};

use crate::render::{default_block, HIGHLIGHT_COLOR};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Crop,
    Arrow,
    Rect,
    Highlight,
    Pen,
    Text,
    Blur,
}

pub const TOOLS: [Tool; 7] = [Tool::Crop, Tool::Arrow, Tool::Rect, Tool::Highlight, Tool::Pen, Tool::Text, Tool::Blur];
pub const DELAYS: [u32; 4] = [0, 3, 5, 10];

impl Tool {
    /// The key under `plugin.screenshot.tool.*`.
    pub fn key(self) -> &'static str {
        match self {
            Tool::Crop => "crop",
            Tool::Arrow => "arrow",
            Tool::Rect => "rect",
            Tool::Highlight => "highlight",
            Tool::Pen => "pen",
            Tool::Text => "text",
            Tool::Blur => "blur",
        }
    }

    /// The icon LiteAura's editor gives the tool.
    pub fn icon(self) -> &'static str {
        match self {
            Tool::Crop => "ui/crop",
            Tool::Arrow => "ui/arrow-up",
            Tool::Rect => "ui/shape",
            Tool::Highlight => "ui/highlight",
            Tool::Pen => "ui/pencil",
            Tool::Text => "ui/type",
            Tool::Blur => "ui/blur",
        }
    }

    /// Freehand tools collect points while dragging.
    pub fn freehand(self) -> bool {
        matches!(self, Tool::Highlight | Tool::Pen)
    }
}

/// The palette: value and the key under `plugin.screenshot.color.*`.
pub const COLORS: [(&str, &str); 8] = [
    ("#e5484d", "red"),
    ("#f76b15", "orange"),
    ("#ffd60a", "yellow"),
    ("#30a46c", "green"),
    ("#3e63dd", "blue"),
    ("#8e4ec6", "purple"),
    ("#111111", "black"),
    ("#ffffff", "white"),
];

/// Line widths for thin, medium and thick, scaled to the shot's size.
pub fn stroke_sizes(width: u32, height: u32) -> [f64; 3] {
    let base = ((width.max(height) as f64) / 640.0).round().max(1.0);
    [2.0 * base, 4.0 * base, 8.0 * base]
}

/// Text height for a stroke width.
pub fn text_size(stroke: f64) -> f64 {
    (stroke * 7.0).round().max(14.0)
}

/// A box from two corners, any drag direction: `(x, y, w, h)`.
pub fn box_from(x0: f64, y0: f64, x1: f64, y1: f64) -> (f64, f64, f64, f64) {
    (x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs())
}

/// A box clamped to a `w x h` picture, in whole pixels; `None` when nothing is left.
pub fn clamp_box(b: (f64, f64, f64, f64), w: u32, h: u32) -> Option<crate::Rect> {
    let (w, h) = (w as f64, h as f64);
    let x0 = b.0.clamp(0.0, w);
    let y0 = b.1.clamp(0.0, h);
    let x1 = (b.0 + b.2).clamp(0.0, w);
    let y1 = (b.1 + b.3).clamp(0.0, h);
    if x1 - x0 < 1.0 || y1 - y0 < 1.0 {
        return None;
    }
    Some(crate::Rect::new(x0.round() as i32, y0.round() as i32, (x1 - x0).round() as u32, (y1 - y0).round() as u32))
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// Drops points closer than `tol` to the last kept one (keeps the ends).
pub fn simplify(points: &[[f64; 2]], tol: f64) -> Vec<[f64; 2]> {
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(points.len().min(4000));
    for p in points {
        if out.last().is_none_or(|l| (p[0] - l[0]).hypot(p[1] - l[1]) >= tol) {
            out.push([r1(p[0]), r1(p[1])]);
        }
    }
    if let (Some(end), true) = (points.last(), out.len() > 1) {
        let e = [r1(end[0]), r1(end[1])];
        if out.last() != Some(&e) {
            out.push(e);
        }
    }
    out.truncate(4000);
    out
}

/// A finished drag: tool, start and end (picture pixels), the freehand
/// points, colour and stroke width.
pub struct Gesture<'a> {
    pub tool: Tool,
    pub from: (f64, f64),
    pub to: (f64, f64),
    pub points: &'a [[f64; 2]],
    pub color: &'a str,
    pub size: f64,
}

/// The item a gesture makes, or `None` for one too small to mean anything
/// (crop and text are not items).
pub fn item_from_gesture(g: &Gesture) -> Option<Value> {
    let (x0, y0) = g.from;
    let (x1, y1) = g.to;
    let b = box_from(x0, y0, x1, y1);
    match g.tool {
        Tool::Arrow => ((x1 - x0).hypot(y1 - y0) >= 4.0)
            .then(|| json!({ "kind": "arrow", "x1": r1(x0), "y1": r1(y0), "x2": r1(x1), "y2": r1(y1), "color": g.color, "size": g.size })),
        Tool::Rect => (b.2 >= 3.0 && b.3 >= 3.0).then(|| json!({ "kind": "rect", "x": r1(b.0), "y": r1(b.1), "w": r1(b.2), "h": r1(b.3), "color": g.color, "size": g.size })),
        Tool::Blur => (b.2 >= 3.0 && b.3 >= 3.0).then(|| json!({ "kind": "blur", "x": r1(b.0), "y": r1(b.1), "w": r1(b.2), "h": r1(b.3), "block": default_block(b.2, b.3) })),
        Tool::Highlight => {
            let pts = simplify(g.points, 1.5);
            // The first colour (red) is the default pick: the highlighter makes it yellow.
            let color = if g.color == COLORS[0].0 { HIGHLIGHT_COLOR } else { g.color };
            (!pts.is_empty()).then(|| json!({ "kind": "highlight", "points": pts, "color": color, "size": (g.size * 4.0).max(12.0) }))
        }
        Tool::Pen => {
            let pts = simplify(g.points, 1.0);
            (!pts.is_empty()).then(|| json!({ "kind": "pen", "points": pts, "color": g.color, "size": g.size }))
        }
        Tool::Crop | Tool::Text => None,
    }
}

/// A text item at (`x`, `y`), the top-left corner.
pub fn text_item(x: f64, y: f64, text: &str, color: &str, stroke: f64) -> Option<Value> {
    let t = text.trim();
    (!t.is_empty()).then(|| json!({ "kind": "text", "x": r1(x), "y": r1(y), "text": t, "color": color, "size": text_size(stroke) }))
}

/// Undo and redo over whole edits (items and crop), LiteAura's `EditHistory`.
#[derive(Clone, Debug, Default)]
pub struct History {
    undo: Vec<(Vec<Value>, Option<crate::Rect>)>,
    redo: Vec<(Vec<Value>, Option<crate::Rect>)>,
}

impl History {
    /// Most steps kept.
    pub const MAX: usize = 100;

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Remember `before`, the edit as it was before a change.
    pub fn push(&mut self, before: (Vec<Value>, Option<crate::Rect>)) {
        self.undo.push(before);
        if self.undo.len() > Self::MAX {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The edit to go back to, given the current one.
    pub fn undo(&mut self, now: (Vec<Value>, Option<crate::Rect>)) -> Option<(Vec<Value>, Option<crate::Rect>)> {
        let prev = self.undo.pop()?;
        self.redo.push(now);
        Some(prev)
    }

    pub fn redo(&mut self, now: (Vec<Value>, Option<crate::Rect>)) -> Option<(Vec<Value>, Option<crate::Rect>)> {
        let next = self.redo.pop()?;
        self.undo.push(now);
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_scale_with_the_shot() {
        assert_eq!(stroke_sizes(1024, 600), [4.0, 8.0, 16.0]);
        assert_eq!(stroke_sizes(300, 200), [2.0, 4.0, 8.0]);
        assert_eq!(text_size(2.0), 14.0);
        assert_eq!(text_size(4.0), 28.0);
    }

    #[test]
    fn gestures_make_items() {
        let g = |tool, to| Gesture { tool, from: (10.0, 10.0), to, points: &[], color: "#e5484d", size: 4.0 };
        assert!(item_from_gesture(&g(Tool::Arrow, (11.0, 11.0))).is_none());
        let a = item_from_gesture(&g(Tool::Arrow, (60.0, 40.0))).unwrap();
        assert_eq!(a["x2"], 60.0);
        let r = item_from_gesture(&g(Tool::Rect, (2.0, 2.0))).unwrap();
        assert_eq!((r["x"].as_f64(), r["w"].as_f64()), (Some(2.0), Some(8.0)));
        let b = item_from_gesture(&g(Tool::Blur, (70.0, 70.0))).unwrap();
        assert_eq!(b["block"], 10.0);
        let pts = [[0.0, 0.0], [0.2, 0.2], [5.0, 5.0]];
        let h = item_from_gesture(&Gesture { tool: Tool::Highlight, from: (0.0, 0.0), to: (5.0, 5.0), points: &pts, color: "#e5484d", size: 2.0 }).unwrap();
        assert_eq!(h["color"], HIGHLIGHT_COLOR);
        assert_eq!(h["size"], 12.0);
        assert_eq!(h["points"].as_array().unwrap().len(), 2);
        for it in [a, r, b, h] {
            assert!(crate::render::normalize(&it).is_ok(), "{it}");
        }
        assert!(text_item(1.0, 2.0, "  ", "#fff", 4.0).is_none());
        assert_eq!(text_item(1.0, 2.0, " hi ", "#ffffff", 4.0).unwrap()["size"], 28.0);
    }

    #[test]
    fn boxes_clamp() {
        assert_eq!(clamp_box(box_from(50.0, 50.0, -10.0, 5.0), 40, 40), Some(crate::Rect::new(0, 5, 40, 35)));
        assert_eq!(clamp_box((50.0, 50.0, 3.0, 3.0), 40, 40), None);
    }

    #[test]
    fn history_walks_both_ways() {
        let mut h = History::default();
        let e = |n: usize| (vec![json!(n); n], None);
        h.push(e(0));
        h.push(e(1));
        assert_eq!(h.undo(e(2)).unwrap().0.len(), 1);
        assert_eq!(h.undo(e(1)).unwrap().0.len(), 0);
        assert!(h.undo(e(0)).is_none());
        assert_eq!(h.redo(e(0)).unwrap().0.len(), 1);
        h.push(e(5));
        assert!(!h.can_redo());
    }
}
