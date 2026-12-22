//! Choosing a region or a window over the frozen screen (LiteAura's region
//! overlay and window picker in `web/capture.js`).
//!
//! The whole screen is grabbed first and shown on an overlay layer, frozen:
//! the user drags a rectangle (Region) or clicks a window, whose outline
//! follows the pointer (Window). Enter takes a region already drawn, Esc or
//! the right button cancels. Only the parts that change are repainted: the
//! old and the new selection with their labels.

use lite_screenshot_core::grab::Frame;
use lite_screenshot_core::Rect;
use lite_ui::canvas::{blend_device, fill_rect, fill_rrect};
use lite_ui::color::{fade, rgba};
use lite_ui::geom::{inflate, union};
use lite_ui::imageview::{paint_scaled, Quality};
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{i18n, theme, Canvas, Text, Weight, R};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickMode {
    Region,
    Window,
}

pub struct Pick {
    pub mode: PickMode,
    pub frame: Frame,
    pm: Option<Pixmap>,
    pub w: f32,
    pub h: f32,
    drag: Option<((f32, f32), (f32, f32))>,
    /// The chosen area (logical pixels).
    pub sel: Option<R>,
    /// Windows on screen (logical rectangles on this output, top first)
    /// with their titles.
    pub wins: Vec<(R, String)>,
    /// Where the overlay's output sits in the layout (logical px): the
    /// overlay covers that output only, its points are relative to it.
    pub origin: (f32, f32),
    pub hover: Option<usize>,
}

/// What the overlay asks of the app.
pub enum PickEvent {
    None,
    Repaint(R),
    /// Done: the area in layout pixels and the window's title (window mode).
    Take(Rect, String),
    Cancel,
}

impl Pick {
    /// `output`: the layout rectangle (logical px) of the output the overlay
    /// goes on, `None` for the whole layout.
    pub fn new(mode: PickMode, frame: Frame, wins: Vec<(R, String)>, output: Option<R>) -> Pick {
        let part = output.map(|o| frame.to_buffer(Rect::new(o.0.round() as i32, o.1.round() as i32, o.2.round() as u32, o.3.round() as u32)));
        let pm = frame.rgba(part).ok().and_then(crate::editor::to_pixmap);
        let origin = output.map(|o| (o.0, o.1)).unwrap_or((0.0, 0.0));
        let wins = wins.into_iter().map(|(r, t)| ((r.0 - origin.0, r.1 - origin.1, r.2, r.3), t)).collect();
        Pick { mode, frame, pm, w: 0.0, h: 0.0, drag: None, sel: None, wins, hover: None, origin }
    }

    fn hint(&self) -> &'static str {
        match self.mode {
            PickMode::Region => i18n::t("plugin.screenshot.pick.region"),
            PickMode::Window => i18n::t("plugin.screenshot.pick.window"),
        }
    }

    fn current(&self) -> Option<R> {
        match self.mode {
            PickMode::Region => self.drag.map(|(a, b)| (a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs())).or(self.sel),
            PickMode::Window => self.hover.and_then(|i| self.wins.get(i)).map(|(r, _)| *r),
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
        if let Some(pm) = &self.pm {
            let exact = (pm.width() as f32 - (self.w * cv.scale()).round()).abs() < 1.0;
            if exact {
                let (ox, oy) = (0, 0);
                blend_device(cv, pm.as_ref(), 0, 0, pm.width(), pm.height(), ox, oy);
            } else {
                paint_scaled(cv, pm.as_ref(), (0.0, 0.0, self.w, self.h), cv.clip(), Quality::Best);
            }
        }
        let dim = rgba(0, 0, 0, 0.42);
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
                let s = self.frame.scale;
                let label = match (self.mode, self.hover.and_then(|i| self.wins.get(i))) {
                    (PickMode::Window, Some((_, t))) if !t.is_empty() => t.clone(),
                    _ => format!("{} \u{00d7} {}", (r.2 * s).round(), (r.3 * s).round()),
                };
                let lw = text.width(&label, 12.0, Weight::Medium).min(320.0) + 16.0;
                let ly = if r.1 >= 28.0 { r.1 - 26.0 } else { r.1 + 4.0 };
                fill_rrect(cv, r.0, ly, lw, 22.0, 6.0, fade(th.color("palette.panel"), 0.92));
                text.draw_fit(cv, &label, r.0 + 8.0, ly + 15.0, 12.0, Weight::Medium, th.color("palette.text"), lw - 16.0);
            }
            None => fill_rect(cv, 0.0, 0.0, self.w, self.h, dim),
        }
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
        self.wins.iter().position(|(r, _)| lite_ui::inside(*r, x, y))
    }

    pub fn motion(&mut self, x: f32, y: f32) -> PickEvent {
        let before = Self::touched(self.current());
        match self.mode {
            PickMode::Region => match &mut self.drag {
                Some((_, b)) => *b = (x.clamp(0.0, self.w), y.clamp(0.0, self.h)),
                None => return PickEvent::None,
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
                let Some((a, _)) = self.drag.take() else { return PickEvent::None };
                let r = (a.0.min(x), a.1.min(y), (a.0 - x).abs(), (a.1 - y).abs());
                if r.2 < 4.0 || r.3 < 4.0 {
                    // A click without a drag: nothing chosen yet.
                    let before = Self::touched(Some(r));
                    self.sel = None;
                    return PickEvent::Repaint(before);
                }
                self.sel = Some(r);
                self.take()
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
            PickMode::Region => self.sel,
            PickMode::Window => self.current(),
        };
        let Some(r) = r else { return PickEvent::None };
        let title = match self.mode {
            PickMode::Window => self.hover.and_then(|i| self.wins.get(i)).map(|(_, t)| t.clone()).unwrap_or_default(),
            PickMode::Region => String::new(),
        };
        let (ox, oy) = self.origin;
        PickEvent::Take(Rect::new((r.0 + ox).round() as i32, (r.1 + oy).round() as i32, r.2.round() as u32, r.3.round() as u32), title)
    }
}
