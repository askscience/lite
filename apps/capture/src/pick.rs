//! Choosing the region or the window to record (LiteAura's picker in
//! `web/picker.js`), on a see-through overlay layer over the live screen
//! (nothing is grabbed: a recording follows the screen anyway).
//!
//! The user drags a rectangle (Region) or clicks a window, whose outline
//! follows the pointer (Window). A region can keep a shape (16:9, 9:16, 1:1);
//! Enter, a double click or the button takes it, Esc or the right button
//! cancels. Only the parts that change are repainted: the
//! old and the new selection with their labels.

use lite_capture_core::Rect;
use std::time::{Duration, Instant};

use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::color::{fade, rgba};
use lite_ui::geom::{inflate, union};
use lite_ui::tiny_skia::Color;
use lite_ui::{i18n, inside, theme, widgets, Canvas, Text, Weight, R};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickMode {
    Region,
    Window,
}

/// The shapes a region can keep: name and width over height.
const SHAPES: [(&str, f32); 4] = [("", 0.0), ("16:9", 16.0 / 9.0), ("9:16", 9.0 / 16.0), ("1:1", 1.0)];
/// A smaller region is no choice.
const LEAST: f32 = 16.0;
const DOUBLE: Duration = Duration::from_millis(400);

/// The bar of the region picker.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    Shape(usize),
    Cancel,
    Use,
}

pub struct Pick {
    pub mode: PickMode,
    /// Layout pixels per logical pixel (the screen's scale).
    pub scale: f32,
    pub w: f32,
    pub h: f32,
    drag: Option<((f32, f32), (f32, f32))>,
    /// The chosen area (logical pixels).
    pub sel: Option<R>,
    /// Windows on screen (logical rectangles, top first): rectangle, title,
    /// sway's container id.
    pub wins: Vec<(R, String, i64)>,
    /// Where the overlay's output sits in the layout (logical px): the
    /// overlay covers that output only, its points are relative to it.
    pub origin: (f32, f32),
    pub hover: Option<usize>,
    shape: usize,
    bar: R,
    parts: Vec<(R, Part)>,
    over: Option<Part>,
    clicked: Option<Instant>,
}

/// What the overlay asks of the app.
pub enum PickEvent {
    None,
    Repaint(R),
    /// Done: the area in layout pixels, the window's title and container
    /// (window mode).
    Take(Rect, String, Option<i64>),
    Cancel,
}

impl Pick {
    /// `wins` in layout coordinates; `origin`: the overlay's output in the
    /// layout (logical px).
    pub fn new(mode: PickMode, scale: f32, wins: Vec<(R, String, i64)>, origin: (f32, f32)) -> Pick {
        let wins = wins.into_iter().map(|(r, t, id)| ((r.0 - origin.0, r.1 - origin.1, r.2, r.3), t, id)).collect();
        Pick { mode, scale, w: 0.0, h: 0.0, drag: None, sel: None, wins, hover: None, origin, shape: 0, bar: (0.0, 0.0, 0.0, 0.0), parts: Vec::new(), over: None, clicked: None }
    }

    fn hint(&self) -> &'static str {
        match self.mode {
            PickMode::Region => i18n::t("plugin.capture.pick.region"),
            PickMode::Window => i18n::t("plugin.capture.pick.window"),
        }
    }

    fn current(&self) -> Option<R> {
        match self.mode {
            PickMode::Region => self.drag.map(|(a, b)| self.shaped((a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs()))).or(self.sel),
            PickMode::Window => self.hover.and_then(|i| self.wins.get(i)).map(|(r, _, _)| *r),
        }
    }

    /// The region with the chosen shape: its height follows its width, on screen.
    fn shaped(&self, (x, y, mut w, mut h): R) -> R {
        let ratio = SHAPES[self.shape].1;
        if ratio > 0.0 {
            h = (w / ratio).round();
            if y + h > self.h {
                h = (self.h - y).max(0.0);
                w = (h * ratio).round();
            }
        }
        (x, y, w, h)
    }

    fn cancel_button() -> Button<'static> {
        Button::new(i18n::t("plugin.capture.cancel"), ButtonKind::Secondary)
    }

    fn use_button(&self) -> Button<'static> {
        let ready = self.sel.is_some_and(|r| r.2 >= LEAST && r.3 >= LEAST);
        Button::new(i18n::t("plugin.capture.pick.use"), ButtonKind::Primary).disabled(!ready)
    }

    /// The overlay has its size: the bar goes at the bottom, in two rows where
    /// one does not fit.
    pub fn resize(&mut self, text: &Text, w: f32, h: f32) {
        (self.w, self.h) = (w, h);
        self.parts.clear();
        if self.mode != PickMode::Region {
            return;
        }
        let widest = SHAPES.iter().map(|(n, _)| text.width(if n.is_empty() { i18n::t("plugin.capture.pick.free") } else { n }, 13.0, Weight::Medium)).fold(0.0, f32::max);
        let seg = ((widest + 24.0) * 4.0).ceil();
        let (cw, uw) = (Self::cancel_button().width(text), self.use_button().width(text));
        let one = seg + 12.0 + cw + 8.0 + uw + 20.0;
        let two = one > w - 16.0;
        let (bw, bh) = if two { (seg.max(cw + 8.0 + uw) + 20.0, 94.0) } else { (one, 52.0) };
        self.bar = (((w - bw) / 2.0).round(), h - bh - 18.0, bw, bh);
        let b = self.bar;
        let s = (b.0 + 10.0, b.1 + 10.0, if two { bw - 20.0 } else { seg }, 32.0);
        self.parts.extend((0..SHAPES.len()).map(|i| (lite_ui::tabs::rect(s, SHAPES.len(), i), Part::Shape(i))));
        let y = b.1 + bh - 42.0;
        self.parts.push(((b.0 + bw - 10.0 - uw - 8.0 - cw, y, cw, 32.0), Part::Cancel));
        self.parts.push(((b.0 + bw - 10.0 - uw, y, uw, 32.0), Part::Use));
    }

    fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        self.parts.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, p)| *p)
    }

    fn paint_bar(&self, cv: &mut Canvas, text: &mut Text) {
        let b = self.bar;
        if self.parts.is_empty() || !cv.visible(b.0, b.1, b.2, b.3) {
            return;
        }
        let th = theme::current();
        fill_rrect(cv, b.0, b.1, b.2, b.3, 14.0, fade(th.color("palette.panel"), 0.96));
        let hover = |p: Part| (self.over == Some(p)) as u8 as f32;
        let (first, last) = (self.parts[0].0, self.parts[SHAPES.len() - 1].0);
        let names = SHAPES.map(|(n, _)| if n.is_empty() { i18n::t("plugin.capture.pick.free") } else { n });
        widgets::segmented(cv, text, (first.0, first.1, last.0 + last.2 - first.0, first.3), &names, self.shape, |i| hover(Part::Shape(i)));
        for (r, p) in &self.parts {
            let k = hover(*p);
            match p {
                Part::Shape(_) => {}
                Part::Cancel => Self::cancel_button().paint(cv, text, *r, k),
                Part::Use => self.use_button().paint(cv, text, *r, k),
            }
        }
    }

    /// The screen area a selection touches: its frame and its size label.
    fn touched(r: Option<R>) -> R {
        match r {
            Some(r) => inflate((r.0, r.1 - 30.0, r.2.max(120.0), r.3 + 30.0), 6.0),
            None => (0.0, 0.0, 0.0, 0.0),
        }
    }

    pub fn paint(&self, cv: &mut Canvas, text: &mut Text) {
        let th = theme::current();
        cv.fill(Color::TRANSPARENT);
        let dim = rgba(0, 0, 0, 0.36);
        let accent = th.color("palette.accent");
        match self.current() {
            Some(r) => {
                fill_rect(cv, 0.0, 0.0, self.w, r.1.max(0.0), dim);
                fill_rect(cv, 0.0, r.1 + r.3, self.w, (self.h - r.1 - r.3).max(0.0), dim);
                fill_rect(cv, 0.0, r.1, r.0.max(0.0), r.3, dim);
                fill_rect(cv, r.0 + r.2, r.1, (self.w - r.0 - r.2).max(0.0), r.3, dim);
                let b = 2.0;
                fill_rect(cv, r.0 - b, r.1 - b, r.2 + 2.0 * b, b, accent);
                fill_rect(cv, r.0 - b, r.1 + r.3, r.2 + 2.0 * b, b, accent);
                fill_rect(cv, r.0 - b, r.1, b, r.3, accent);
                fill_rect(cv, r.0 + r.2, r.1, b, r.3, accent);
                // The size in pixels of the shot, or the window's title.
                let s = self.scale;
                let label = match (self.mode, self.hover.and_then(|i| self.wins.get(i))) {
                    (PickMode::Window, Some((_, t, _))) if !t.is_empty() => t.clone(),
                    _ => format!("{} \u{00d7} {}", (r.2 * s).round(), (r.3 * s).round()),
                };
                let lw = text.width(&label, 12.0, Weight::Medium).min(320.0) + 16.0;
                let ly = if r.1 >= 28.0 { r.1 - 26.0 } else { r.1 + 4.0 };
                fill_rrect(cv, r.0, ly, lw, 22.0, 6.0, fade(th.color("palette.panel"), 0.92));
                text.draw_fit(cv, &label, r.0 + 8.0, ly + 15.0, 12.0, Weight::Medium, th.color("palette.text"), lw - 16.0);
            }
            None => fill_rect(cv, 0.0, 0.0, self.w, self.h, dim),
        }
        self.paint_bar(cv, text);
        // The hint, centred near the top.
        let hint = self.hint();
        let hw = text.width(hint, 13.0, Weight::Medium) + 28.0;
        let hr = (((self.w - hw) / 2.0).round(), 18.0, hw, 32.0);
        fill_rrect(cv, hr.0, hr.1, hr.2, hr.3, 16.0, fade(th.color("palette.panel"), 0.94));
        text.draw_center(cv, hint, hr.0 + hr.2 / 2.0, hr.1 + 21.0, 13.0, Weight::Medium, th.color("palette.text"));
    }

    fn hint_rect(&self) -> R {
        (0.0, 10.0, self.w, 48.0)
    }

    fn window_at(&self, x: f32, y: f32) -> Option<usize> {
        self.wins.iter().position(|(r, _, _)| lite_ui::inside(*r, x, y))
    }

    pub fn motion(&mut self, x: f32, y: f32) -> PickEvent {
        let before = Self::touched(self.current());
        match self.mode {
            PickMode::Region => match &mut self.drag {
                Some((_, b)) => *b = (x.clamp(0.0, self.w), y.clamp(0.0, self.h)),
                None => {
                    let over = self.part_at(x, y);
                    if over == self.over {
                        return PickEvent::None;
                    }
                    self.over = over;
                    return PickEvent::Repaint(self.bar);
                }
            },
            PickMode::Window => {
                let h = self.window_at(x, y);
                if h == self.hover {
                    return PickEvent::None;
                }
                self.hover = h;
            }
        }
        PickEvent::Repaint(union(union(before, Self::touched(self.current())), self.hint_rect()))
    }

    pub fn press(&mut self, x: f32, y: f32) -> PickEvent {
        if self.mode == PickMode::Region {
            match self.part_at(x, y) {
                Some(Part::Shape(i)) => {
                    let before = Self::touched(self.sel);
                    self.shape = i;
                    self.sel = self.sel.map(|r| self.shaped(r));
                    return PickEvent::Repaint(union(union(before, Self::touched(self.sel)), self.bar));
                }
                Some(Part::Cancel) => return PickEvent::Cancel,
                Some(Part::Use) => return self.take(),
                None if inside(self.bar, x, y) => return PickEvent::None,
                None => {}
            }
            if self.sel.is_some() && self.clicked.is_some_and(|t| t.elapsed() < DOUBLE) {
                return self.take();
            }
            self.clicked = Some(Instant::now());
            if self.sel.is_some_and(|r| inside(r, x, y)) {
                // Perhaps the first of a double click: the region stays until a drag.
                self.drag = Some(((x, y), (x, y)));
                return PickEvent::None;
            }
            let before = Self::touched(self.current());
            self.sel = None;
            self.drag = Some(((x, y), (x, y)));
            return PickEvent::Repaint(union(before, self.hint_rect()));
        }
        PickEvent::None
    }

    pub fn release(&mut self, x: f32, y: f32) -> PickEvent {
        match self.mode {
            PickMode::Region => {
                if self.drag.is_none() {
                    return PickEvent::None;
                }
                let r = self.current().unwrap_or_default();
                let before = union(Self::touched(Some(r)), Self::touched(self.sel));
                self.drag = None;
                if r.2 >= 4.0 && r.3 >= 4.0 {
                    self.sel = Some(r);
                }
                PickEvent::Repaint(union(union(before, Self::touched(self.sel)), self.bar))
            }
            PickMode::Window => {
                self.hover = self.window_at(x, y);
                self.take()
            }
        }
    }

    /// Enter: take what is chosen.
    pub fn take(&self) -> PickEvent {
        let r = match self.mode {
            PickMode::Region => self.sel.filter(|r| r.2 >= LEAST && r.3 >= LEAST),
            PickMode::Window => self.current(),
        };
        let Some(r) = r else { return PickEvent::None };
        let win = match self.mode {
            PickMode::Window => self.hover.and_then(|i| self.wins.get(i)),
            PickMode::Region => None,
        };
        let s = self.scale;
        let (ox, oy) = self.origin;
        let rect = Rect::new(((r.0 + ox) * s).round() as i32, ((r.1 + oy) * s).round() as i32, (r.2 * s).round() as u32, (r.3 * s).round() as u32);
        PickEvent::Take(rect, win.map(|w| w.1.clone()).unwrap_or_default(), win.map(|w| w.2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region() -> Pick {
        let mut p = Pick::new(PickMode::Region, 2.0, Vec::new(), (100.0, 0.0));
        p.resize(&Text::new(), 1000.0, 600.0);
        p
    }

    #[test]
    fn a_region_is_drawn_shaped_and_taken() {
        let mut p = region();
        p.press(100.0, 100.0);
        p.motion(420.0, 300.0);
        p.release(420.0, 300.0);
        assert_eq!(p.sel, Some((100.0, 100.0, 320.0, 200.0)));
        let wide = p.parts[1].0;
        p.press(wide.0 + 5.0, wide.1 + 5.0);
        assert_eq!(p.sel, Some((100.0, 100.0, 320.0, 180.0)));
        let ok = p.parts.last().unwrap().0;
        let PickEvent::Take(r, _, id) = p.press(ok.0 + 5.0, ok.1 + 5.0) else { panic!("not taken") };
        assert_eq!((r, id), (Rect::new(400, 200, 640, 360), None));
    }

    #[test]
    fn a_click_chooses_nothing() {
        let mut p = region();
        p.press(100.0, 100.0);
        p.release(100.0, 100.0);
        assert!(p.sel.is_none() && matches!(p.take(), PickEvent::None));
    }

    #[test]
    fn a_tall_shape_stays_on_the_screen() {
        let mut p = region();
        p.shape = 2;
        assert_eq!(p.shaped((0.0, 200.0, 600.0, 10.0)), (0.0, 200.0, 225.0, 400.0));
    }
}
