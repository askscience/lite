//! The editor pane: the shot fitted to the pane, the tools row (crop, arrow,
//! rectangle, highlighter, pen, text, pixelate; colour, line width; undo,
//! redo) and the gestures that make items (LiteAura's `web/editor.js`).
//!
//! The picture on screen is the core's own rendering of the items
//! (`render::render`, without the crop), so what is seen is what Copy and
//! Save export. It is made again only when the item list changes; while a
//! drag runs only the shape being drawn is painted over it, as a vector
//! preview, and only its bounding box is repainted. The crop shows as a
//! dimmed frame.

use std::path::Path;

use lite_screenshot_core::render;
use lite_screenshot_core::shapes::{self, Gesture, History, Tool, COLORS, TOOLS};
use lite_screenshot_core::store::{self, Shot};
use lite_screenshot_core::Rect;
use lite_ui::canvas::{fill_circle, fill_rect, fill_rrect};
use lite_ui::color::{fade, rgba};
use lite_ui::field::TextField;
use lite_ui::imageview::{ImageView, Quality};
use lite_ui::tiny_skia::{Color, LineCap, LineJoin, PathBuilder, Pixmap, Stroke, Transform};
use lite_ui::{button, i18n, icon, theme, Canvas, Text, Weight, R};
use serde_json::Value;

/// Height of the tools row.
pub const TOOLS_H: f32 = 46.0;
const BTN: f32 = 32.0;
const SWATCH: f32 = 20.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Part {
    Tool(u8),
    Color(u8),
    Size(u8),
    Undo,
    Redo,
    Back,
    Canvas,
}

struct Drag {
    from: (f64, f64),
    to: (f64, f64),
    points: Vec<[f64; 2]>,
    /// The screen area the preview covers now (to repaint when it moves).
    area: R,
}

/// What a gesture asks the window to do.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Done {
    Nothing,
    /// Repaint this area.
    Area(R),
    /// The edit changed: repaint the canvas, save soon.
    Changed,
}

pub struct Editor {
    pub shot: Option<Shot>,
    orig: Option<image::RgbaImage>,
    /// The items drawn over the original at full size (no crop).
    view: Option<Pixmap>,
    pub items: Vec<Value>,
    pub crop: Option<Rect>,
    pub hist: History,
    pub tool: Tool,
    pub color: usize,
    pub size: usize,
    pub iv: ImageView,
    drag: Option<Drag>,
    /// The text being typed: where (picture pixels) and the field.
    pub typing: Option<((f64, f64), TextField)>,
    /// Saved to the history yet?
    pub dirty: bool,
    pub area: R,
    pub canvas: R,
    pub parts: Vec<(R, Part)>,
    pub error: Option<String>,
}

impl Default for Editor {
    fn default() -> Self {
        Editor {
            shot: None,
            orig: None,
            view: None,
            items: Vec::new(),
            crop: None,
            hist: History::default(),
            tool: Tool::Arrow,
            color: 0,
            size: 1,
            iv: { let mut v = ImageView::default(); v.upscale = false; v },
            drag: None,
            typing: None,
            dirty: false,
            area: (0.0, 0.0, 0.0, 0.0),
            canvas: (0.0, 0.0, 0.0, 0.0),
            parts: Vec::new(),
            error: None,
        }
    }
}

/// An opaque RGBA picture as a pixmap (the same bytes: opaque pixels are
/// already premultiplied).
pub fn to_pixmap(img: image::RgbaImage) -> Option<Pixmap> {
    let (w, h) = (img.width(), img.height());
    Pixmap::from_vec(img.into_raw(), lite_ui::tiny_skia::IntSize::from_wh(w, h)?)
}

fn color_of(hex: &str) -> Color {
    let c = render::parse_color(hex).unwrap_or([229, 72, 77]);
    rgba(c[0], c[1], c[2], 1.0)
}

impl Editor {
    pub fn is_open(&self) -> bool {
        self.shot.is_some()
    }

    pub fn id(&self) -> Option<&str> {
        self.shot.as_ref().map(|s| s.id.as_str())
    }

    pub fn close(&mut self) {
        *self = Editor { tool: self.tool, color: self.color, size: self.size, area: self.area, ..Editor::default() };
    }

    /// Opens `shot`: reads its original and draws its items.
    pub fn open(&mut self, home: &Path, uid: &str, shot: Shot) {
        let keep = (self.tool, self.color, self.size, self.area);
        self.close();
        (self.tool, self.color, self.size, self.area) = keep;
        self.error = None;
        let orig = store::original_path(home, uid, &shot.id).ok().and_then(|p| image::open(p).ok()).map(|i| i.to_rgba8());
        if orig.is_none() {
            self.error = Some(i18n::t("plugin.screenshot.error.load").to_string());
        }
        self.items = shot.items.clone();
        self.crop = shot.crop;
        self.iv.set_source(shot.width.max(1), shot.height.max(1));
        self.orig = orig;
        self.shot = Some(shot);
        self.render();
        self.place_canvas();
    }

    /// The shot changed outside (the assistant): take its edit, keep the tools.
    pub fn reload(&mut self, shot: Shot) {
        if self.shot.as_ref().is_some_and(|s| s.id == shot.id) {
            self.items = shot.items.clone();
            self.crop = shot.crop;
            self.shot = Some(shot);
            self.hist.clear();
            self.dirty = false;
            self.render();
        }
    }

    fn render(&mut self) {
        self.view = self.orig.as_ref().and_then(|o| to_pixmap(render::render(o, &self.items, None).0));
    }

    fn sizes(&self) -> [f64; 3] {
        self.shot.as_ref().map(|s| shapes::stroke_sizes(s.width, s.height)).unwrap_or([2.0, 4.0, 8.0])
    }

    fn stroke(&self) -> f64 {
        self.sizes()[self.size.min(2)]
    }

    fn color_hex(&self) -> &'static str {
        COLORS[self.color.min(COLORS.len() - 1)].0
    }

    /// Lays out the tools row(s) and the canvas inside `area`; `back` puts a
    /// Back button first (stacked panes).
    pub fn layout(&mut self, text: &Text, area: R, back: bool) {
        self.area = area;
        self.parts.clear();
        let _ = text;
        let mut x = area.0 + 10.0;
        let mut y = area.1 + (TOOLS_H - BTN) / 2.0;
        let right = area.0 + area.2 - 10.0;
        if back {
            self.parts.push(((x, y, BTN, BTN), Part::Back));
            x += BTN + 8.0;
        }
        for (i, _) in TOOLS.iter().enumerate() {
            self.parts.push(((x, y, BTN, BTN), Part::Tool(i as u8)));
            x += BTN + 2.0;
        }
        // Colours and sizes, on a second row when the first is full.
        let style_w = COLORS.len() as f32 * (SWATCH + 6.0) + 10.0 + 3.0 * 26.0 + 10.0 + 2.0 * (BTN + 2.0);
        let mut rows = 1.0;
        if x + 10.0 + style_w > right {
            rows = 2.0;
            x = area.0 + 10.0;
            y += TOOLS_H - 6.0;
        } else {
            x += 10.0;
        }
        for i in 0..COLORS.len() {
            self.parts.push(((x, y + (BTN - SWATCH) / 2.0, SWATCH, SWATCH), Part::Color(i as u8)));
            x += SWATCH + 6.0;
        }
        x += 10.0;
        for i in 0..3 {
            self.parts.push(((x, y + (BTN - 24.0) / 2.0, 24.0, 24.0), Part::Size(i as u8)));
            x += 26.0;
        }
        x += 10.0;
        self.parts.push(((x, y, BTN, BTN), Part::Undo));
        x += BTN + 2.0;
        self.parts.push(((x, y, BTN, BTN), Part::Redo));
        let top = area.1 + TOOLS_H * rows - if rows > 1.0 { 6.0 } else { 0.0 };
        self.canvas = (area.0 + 12.0, top + 4.0, (area.2 - 24.0).max(0.0), (area.1 + area.3 - top - 16.0).max(0.0));
        self.parts.push((self.canvas, Part::Canvas));
        self.place_canvas();
    }

    fn place_canvas(&mut self) {
        self.iv.layout(self.canvas);
    }

    pub fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        self.parts.iter().find(|(r, _)| lite_ui::inside(*r, x, y)).map(|(_, p)| *p)
    }

    pub fn rect_of(&self, p: Part) -> Option<R> {
        self.parts.iter().find(|(_, q)| *q == p).map(|(r, _)| *r)
    }

    /// The tools row(s): the strip above the canvas.
    pub fn tools_area(&self) -> R {
        (self.area.0, self.area.1, self.area.2, (self.canvas.1 - self.area.1).max(0.0))
    }

    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, hover: &dyn Fn(Part) -> f32) {
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        for (r, p) in self.parts.clone() {
            let h = hover(p);
            match p {
                Part::Back => lite_ui::panes::back_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, h),
                Part::Tool(i) => {
                    let t = TOOLS[i as usize];
                    let on = t == self.tool;
                    if on {
                        fill_rrect(cv, r.0, r.1, r.2, r.3, 8.0, fade(accent, 0.18));
                    }
                    tool_button(cv, r, t.icon(), if on { accent } else { fg }, h);
                }
                Part::Color(i) => {
                    let c = color_of(COLORS[i as usize].0);
                    let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
                    if i as usize == self.color {
                        fill_circle(cv, cx, cy, r.2 / 2.0 + 3.0, accent);
                        fill_circle(cv, cx, cy, r.2 / 2.0 + 1.5, th.color("palette.panel"));
                    } else if h > 0.0 {
                        fill_circle(cv, cx, cy, r.2 / 2.0 + 2.0, fade(fg, 0.15 * h));
                    }
                    fill_circle(cv, cx, cy, r.2 / 2.0, c);
                    fill_circle(cv, cx, cy, r.2 / 2.0 - 0.5, c);
                    if COLORS[i as usize].1 == "white" || COLORS[i as usize].1 == "black" {
                        lite_ui::canvas::fill_ring(cv, (cx - r.2 / 2.0, cy - r.2 / 2.0, r.2, r.2, r.2 / 2.0), (cx - r.2 / 2.0 + 1.0, cy - r.2 / 2.0 + 1.0, r.2 - 2.0, r.2 - 2.0, r.2 / 2.0 - 1.0), fade(fg, 0.25));
                    }
                }
                Part::Size(i) => {
                    let on = i as usize == self.size;
                    if on || h > 0.0 {
                        fill_rrect(cv, r.0, r.1, r.2, r.3, 6.0, fade(if on { accent } else { fg }, if on { 0.18 } else { 0.08 * h }));
                    }
                    let d = [4.0, 7.0, 11.0][i as usize];
                    fill_circle(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, d / 2.0, if on { accent } else { fg });
                }
                Part::Undo | Part::Redo => {
                    let can = if p == Part::Undo { self.hist.can_undo() } else { self.hist.can_redo() };
                    let name = if p == Part::Undo { "ui/undo" } else { "ui/redo" };
                    let c = if can { fg } else { fade(muted, 0.6) };
                    tool_button(cv, r, name, c, if can { h } else { 0.0 });
                }
                Part::Canvas => {}
            }
        }
        self.paint_canvas(cv, text);
    }

    fn paint_canvas(&mut self, cv: &mut Canvas, text: &mut Text) {
        let th = theme::current();
        let r = self.canvas;
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let Some(pm) = self.view.as_ref() else {
            if let Some(e) = &self.error {
                text.draw_center(cv, e, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 13.0, Weight::Regular, th.color("palette.muted"));
            }
            return;
        };
        let q = if self.drag.is_some() { Quality::Fast } else { Quality::Best };
        self.iv.paint(cv, pm.as_ref(), q);
        let d = self.iv.dest();
        // The crop: everything outside it dimmed, a frame around it.
        let crop = match &self.drag {
            Some(g) if self.tool == Tool::Crop => self.shot.as_ref().and_then(|s| shapes::clamp_box(shapes::box_from(g.from.0, g.from.1, g.to.0, g.to.1), s.width, s.height)),
            _ => self.crop,
        };
        if let Some(c) = crop {
            let (x0, y0) = self.iv.to_screen(c.x as f32, c.y as f32);
            let (x1, y1) = self.iv.to_screen((c.x + c.w as i32) as f32, (c.y + c.h as i32) as f32);
            let dim = rgba(0, 0, 0, 0.5);
            fill_rect(cv, d.0, d.1, d.2, (y0 - d.1).max(0.0), dim);
            fill_rect(cv, d.0, y1, d.2, (d.1 + d.3 - y1).max(0.0), dim);
            fill_rect(cv, d.0, y0, (x0 - d.0).max(0.0), y1 - y0, dim);
            fill_rect(cv, x1, y0, (d.0 + d.2 - x1).max(0.0), y1 - y0, dim);
            outline(cv, (x0, y0, x1 - x0, y1 - y0), th.color("palette.accent"), 1.5);
        }
        if let Some(g) = &self.drag {
            self.paint_preview(cv, g);
        }
        if let Some(((sx, sy), f)) = &self.typing {
            let (x, y) = self.iv.to_screen(*sx as f32, *sy as f32);
            let size = (shapes::text_size(self.stroke()) as f32 * self.iv.scale()).clamp(12.0, 48.0);
            let w = (text.width(f.text(), size, Weight::Medium) + 40.0).max(160.0);
            let fr = (x - 4.0, y - 4.0, w, size + 14.0);
            fill_rrect(cv, fr.0, fr.1, fr.2, fr.3, 6.0, fade(th.color("palette.panel"), 0.92));
            outline(cv, fr, th.color("palette.accent"), 1.5);
            f.paint_bare(cv, text, (fr.0 + 4.0, fr.1, fr.2 - 8.0, fr.3), size.min(22.0), i18n::t("plugin.screenshot.editor.typeHere"));
        }
    }

    fn paint_preview(&self, cv: &mut Canvas, g: &Drag) {
        let s = self.iv.scale();
        let color = color_of(self.color_hex());
        let width = (self.stroke() as f32 * s).max(1.5);
        let sc = |p: (f64, f64)| self.iv.to_screen(p.0 as f32, p.1 as f32);
        match self.tool {
            Tool::Arrow => {
                let (shaft, head) = render::arrow_geometry(g.from.0, g.from.1, g.to.0, g.to.1, self.stroke());
                let a = sc(g.from);
                let b = sc((shaft[0], shaft[1]));
                line(cv, &[a, b], color, width);
                let mut pb = PathBuilder::new();
                let p0 = sc((head[0][0], head[0][1]));
                pb.move_to(p0.0, p0.1);
                for h in &head[1..] {
                    let p = sc((h[0], h[1]));
                    pb.line_to(p.0, p.1);
                }
                pb.close();
                if let Some(path) = pb.finish() {
                    cv.fill_path(&path, &lite_ui::canvas::paint(color), lite_ui::tiny_skia::FillRule::Winding, Transform::identity(), None);
                }
            }
            Tool::Rect | Tool::Blur => {
                let (x0, y0) = sc(g.from);
                let (x1, y1) = sc(g.to);
                let r = (x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs());
                if self.tool == Tool::Blur {
                    fill_rect(cv, r.0, r.1, r.2, r.3, rgba(128, 128, 128, 0.35));
                    outline(cv, r, theme::current().color("palette.text"), 1.0);
                } else {
                    outline(cv, r, color, width);
                }
            }
            Tool::Pen | Tool::Highlight => {
                let pts: Vec<(f32, f32)> = g.points.iter().map(|p| sc((p[0], p[1]))).collect();
                if self.tool == Tool::Highlight {
                    let c = if self.color == 0 { color_of(render::HIGHLIGHT_COLOR) } else { color };
                    line(cv, &pts, fade(c, 0.45), (self.stroke() as f32 * 4.0).max(12.0) * s);
                } else {
                    line(cv, &pts, color, width);
                }
            }
            Tool::Crop | Tool::Text => {}
        }
    }

    /// Where the preview of `g` lands on screen, with room for the line.
    fn preview_area(&self, g: &Drag) -> R {
        let s = self.iv.scale();
        let pad = ((self.stroke() as f32 * if self.tool == Tool::Highlight { 4.0 } else { 1.0 }).max(14.0) * s * 2.0 + 6.0).max(16.0);
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        let mut add = |p: (f64, f64)| {
            let (x, y) = self.iv.to_screen(p.0 as f32, p.1 as f32);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        };
        add(g.from);
        add(g.to);
        if self.tool.freehand() {
            for p in &g.points {
                add((p[0], p[1]));
            }
        }
        if self.tool == Tool::Crop {
            // The dimmed area changes everywhere.
            return self.canvas;
        }
        (x0 - pad, y0 - pad, x1 - x0 + 2.0 * pad, y1 - y0 + 2.0 * pad)
    }

    fn source_at(&self, x: f32, y: f32) -> (f64, f64) {
        let (sx, sy) = self.iv.to_source(x, y);
        let (w, h) = self.iv.source();
        ((sx as f64).clamp(0.0, w as f64), (sy as f64).clamp(0.0, h as f64))
    }

    fn snapshot(&self) -> (Vec<Value>, Option<Rect>) {
        (self.items.clone(), self.crop)
    }

    /// A press on the canvas: starts a drag, or places the text field.
    pub fn press(&mut self, x: f32, y: f32) -> Done {
        if self.view.is_none() || !lite_ui::inside(self.iv.dest(), x, y) && self.tool != Tool::Crop {
            return Done::Nothing;
        }
        let p = self.source_at(x, y);
        if let Some(done) = self.finish_typing() {
            return done;
        }
        if self.tool == Tool::Text {
            self.typing = Some((p, TextField::new("")));
            return Done::Area(self.canvas);
        }
        let g = Drag { from: p, to: p, points: vec![[p.0, p.1]], area: (x, y, 0.0, 0.0) };
        self.drag = Some(g);
        Done::Nothing
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn motion(&mut self, x: f32, y: f32) -> Done {
        let p = self.source_at(x, y);
        let Some(mut g) = self.drag.take() else { return Done::Nothing };
        g.to = p;
        if self.tool.freehand() && g.points.last().is_none_or(|l| (l[0] - p.0).hypot(l[1] - p.1) >= 0.75) && g.points.len() < 4000 {
            g.points.push([p.0, p.1]);
        }
        let old = g.area;
        g.area = self.preview_area(&g);
        let area = lite_ui::geom::union(old, g.area);
        self.drag = Some(g);
        Done::Area(area)
    }

    pub fn release(&mut self) -> Done {
        let Some(g) = self.drag.take() else { return Done::Nothing };
        let Some(shot) = self.shot.as_ref() else { return Done::Nothing };
        if self.tool == Tool::Crop {
            let before = self.snapshot();
            let b = shapes::box_from(g.from.0, g.from.1, g.to.0, g.to.1);
            // A click (no drag) removes the crop.
            self.crop = if b.2 < 4.0 && b.3 < 4.0 { None } else { shapes::clamp_box(b, shot.width, shot.height) };
            if self.crop == before.1 {
                return Done::Area(self.canvas);
            }
            self.hist.push(before);
            self.dirty = true;
            return Done::Changed;
        }
        let item = shapes::item_from_gesture(&Gesture { tool: self.tool, from: g.from, to: g.to, points: &g.points, color: self.color_hex(), size: self.stroke() });
        match item.and_then(|i| render::normalize(&i).ok()) {
            Some(item) => {
                self.push(item);
                Done::Changed
            }
            None => Done::Area(g.area),
        }
    }

    fn push(&mut self, item: Value) {
        self.hist.push(self.snapshot());
        self.items.push(item);
        self.dirty = true;
        self.render();
    }

    /// Ends the text entry: the text becomes an item (or nothing when empty).
    pub fn finish_typing(&mut self) -> Option<Done> {
        let ((x, y), f) = self.typing.take()?;
        match shapes::text_item(x, y, f.text(), self.color_hex(), self.stroke()).and_then(|i| render::normalize(&i).ok()) {
            Some(item) => {
                self.push(item);
                Some(Done::Changed)
            }
            None => Some(Done::Area(self.canvas)),
        }
    }

    pub fn cancel_typing(&mut self) -> bool {
        self.typing.take().is_some()
    }

    pub fn undo(&mut self) -> bool {
        match self.hist.undo(self.snapshot()) {
            Some((items, crop)) => {
                (self.items, self.crop) = (items, crop);
                self.dirty = true;
                self.render();
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self) -> bool {
        match self.hist.redo(self.snapshot()) {
            Some((items, crop)) => {
                (self.items, self.crop) = (items, crop);
                self.dirty = true;
                self.render();
                true
            }
            None => false,
        }
    }
}

/// An icon button from the catalog by name (LiteAura's `toolButton`).
pub fn tool_button(cv: &mut Canvas, r: R, name: &str, color: Color, hover: f32) {
    let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    button::icon_button(cv, cx, cy, r.2.min(r.3), hover);
    icon::draw(cv, name, cx, cy, (r.2.min(r.3) * 0.56).round(), color);
}

fn outline(cv: &mut Canvas, r: R, c: Color, w: f32) {
    let mut pb = PathBuilder::new();
    pb.push_rect(match lite_ui::tiny_skia::Rect::from_xywh(r.0, r.1, r.2.max(1.0), r.3.max(1.0)) {
        Some(x) => x,
        None => return,
    });
    if let Some(path) = pb.finish() {
        let stroke = Stroke { width: w, line_join: LineJoin::Miter, ..Stroke::default() };
        cv.stroke_path(&path, &lite_ui::canvas::paint(c), &stroke, Transform::identity(), None);
    }
}

fn line(cv: &mut Canvas, pts: &[(f32, f32)], c: Color, w: f32) {
    let Some(first) = pts.first() else { return };
    let mut pb = PathBuilder::new();
    pb.move_to(first.0, first.1);
    if pts.len() == 1 {
        pb.line_to(first.0 + 0.01, first.1);
    }
    for p in &pts[1..] {
        pb.line_to(p.0, p.1);
    }
    if let Some(path) = pb.finish() {
        let stroke = Stroke { width: w, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
        cv.stroke_path(&path, &lite_ui::canvas::paint(c), &stroke, Transform::identity(), None);
    }
}
