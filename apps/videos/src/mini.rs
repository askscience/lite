//! The floating player: a video goes on in a box in a corner of the window
//! while the pages behind it are browsed.
//!
//! The box is part of the window (a card with the title, play and close under
//! the picture); the picture itself stays on its subsurface, so a playing
//! video repaints only its line of progress, and the page under it goes on
//! scrolling by moving its pixels. The subsurface lies over everything the
//! window paints: while a menu or a dialog reaches the box the picture is
//! taken away (`covered`), and the sound goes on.

use lite_ui::button::IconButton;
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::tiny_skia::Color;
use lite_ui::{icon, rgba, slide, theme, widgets, Canvas, Text, Weight, R};
use serde::{Deserialize, Serialize};

use crate::engine::State;
use crate::player::{PHit, PLay, Player};

/// Around the picture, inside the card.
const INSET: f32 = 6.0;
/// The line with the title and the buttons.
const ROW: f32 = 42.0;
const BUTTON: f32 = 34.0;
const RADIUS: f32 = 14.0;
/// The shadow's reach.
pub const SHADOW: f32 = 12.0;
/// A press that moves less than this is a click.
const DRAG_FROM: f32 = 6.0;

/// Where the box rests.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

impl Corner {
    /// The corner nearest to the middle of `r` in a `w` x `h` window.
    pub fn nearest(r: R, w: f32, h: f32) -> Corner {
        match (r.0 + r.2 / 2.0 < w / 2.0, r.1 + r.3 / 2.0 < h / 2.0) {
            (true, true) => Corner::TopLeft,
            (false, true) => Corner::TopRight,
            (true, false) => Corner::BottomLeft,
            (false, false) => Corner::BottomRight,
        }
    }

    pub fn bottom(self) -> bool {
        matches!(self, Corner::BottomLeft | Corner::BottomRight)
    }
}

/// A press on the box: a click, until it moves.
#[derive(Clone, Copy, Debug)]
pub struct Hold {
    from: (f32, f32),
    /// The pointer inside the card.
    grab: (f32, f32),
    /// The card's place once it is dragged.
    at: Option<(f32, f32)>,
}

fn pad(w: f32) -> f32 {
    if lite_ui::compact::is_compact(w) { 10.0 } else { 16.0 }
}

/// The size of the picture's place in a `w` x `h` window, for a video of `size`.
fn picture(w: f32, h: f32, size: (u32, u32)) -> (f32, f32) {
    let wide = if lite_ui::compact::is_compact(w) { (w * 0.55).clamp(170.0, 240.0) } else { (w * 0.32).clamp(240.0, 400.0) };
    let wide = wide.min(w - 2.0 * (pad(w) + INSET)).max(1.0);
    let aspect = if size.0 > 0 && size.1 > 0 { (size.0 as f32 / size.1 as f32).clamp(0.5, 2.4) } else { 16.0 / 9.0 };
    let tall = (wide / aspect).min(h * 0.4).max(1.0);
    // An upright video gets a narrower box, with room for the buttons.
    ((tall * aspect).clamp(170.0_f32.min(wide), wide).round(), tall.round())
}

/// The box in a `w` x `h` window: at `corner`, or at `at` while it is dragged.
pub fn layout(w: f32, h: f32, size: (u32, u32), corner: Corner, at: Option<(f32, f32)>) -> PLay {
    let (pw, ph) = picture(w, h, size);
    let (cw, ch) = (pw + 2.0 * INSET, INSET + ph + 9.0 + ROW);
    let p = pad(w);
    let (left, top) = (p, lite_ui::top::H + 4.0);
    let (right, bottom) = ((w - p - cw).max(0.0), (h - p - ch).max(0.0));
    let (x, y) = match (at, corner) {
        (Some(a), _) => (a.0.clamp(0.0, (w - cw).max(0.0)), a.1.clamp(0.0, (h - ch).max(0.0))),
        (_, Corner::TopLeft) => (left, top),
        (_, Corner::TopRight) => (right, top),
        (_, Corner::BottomLeft) => (left, bottom),
        (_, Corner::BottomRight) => (right, bottom),
    };
    let card = (x.round(), y.round(), cw, ch);
    let stage = (card.0 + INSET, card.1 + INSET, pw, ph);
    let row = card.1 + ch - ROW;
    let by = row + (ROW - BUTTON) / 2.0;
    let close = (card.0 + cw - INSET - BUTTON, by, BUTTON, BUTTON);
    let play = (close.0 - BUTTON - 2.0, by, BUTTON, BUTTON);
    let title_x = card.0 + INSET + 6.0;
    PLay {
        compact: lite_ui::compact::is_compact(w),
        stage,
        bar: card,
        progress: (stage.0, stage.1 + ph + 4.0, pw, 3.0),
        buttons: vec![(play, PHit::Play), (close, PHit::MiniClose)],
        title: (title_x, row, (play.0 - title_x - 6.0).max(0.0), ROW),
        ..PLay::default()
    }
}

impl Player {
    pub fn layout_mini(&mut self, w: f32, h: f32) {
        self.lay = layout(w, h, self.st.size, self.corner, self.hold.and_then(|d| d.at));
    }

    /// The card and its shadow.
    pub fn mini_area(&self) -> R {
        lite_ui::geom::inflate(self.lay.bar, SHADOW)
    }

    pub fn mini_press(&mut self, x: f32, y: f32) {
        let c = self.lay.bar;
        self.hold = Some(Hold { from: (x, y), grab: (x - c.0, y - c.1), at: None });
    }

    /// The pointer moved while the box is held: whether the box goes with it.
    pub fn mini_drag(&mut self, x: f32, y: f32) -> bool {
        let Some(d) = &mut self.hold else { return false };
        if d.at.is_none() && (x - d.from.0).hypot(y - d.from.1) < DRAG_FROM {
            return false;
        }
        d.at = Some((x - d.grab.0, y - d.grab.1));
        true
    }

    /// The box is let go in a `w` x `h` window. True after a click; a dragged
    /// one goes to the nearest corner.
    pub fn mini_release(&mut self, w: f32, h: f32) -> bool {
        let Some(d) = self.hold.take() else { return false };
        if d.at.is_some() {
            self.corner = Corner::nearest(self.lay.bar, w, h);
        }
        d.at.is_none()
    }

    pub fn paint_mini(&self, cv: &mut Canvas, text: &mut Text, hover: &dyn Fn(PHit) -> f32) {
        let l = &self.lay;
        let c = l.bar;
        // The page under it goes on scrolling by moving its pixels.
        slide::fixed(cv, self.mini_area(), false);
        let a = self.mini_area();
        if !cv.visible(a.0, a.1, a.2, a.3) {
            return;
        }
        let th = theme::current();
        widgets::card_shell(cv, c, RADIUS);
        fill_rrect(cv, c.0, c.1, c.2, c.3, RADIUS, th.color("control.menu"));
        let s = l.stage;
        fill_rect(cv, s.0, s.1, s.2, s.3, Color::BLACK);
        let white = rgba(235, 238, 245, 1.0);
        let (cx, cy) = (s.0 + s.2 / 2.0, s.1 + s.3 / 2.0);
        if self.error.is_some() || self.st.state == State::Error {
            icon::draw(cv, "ui/warning", cx, cy, 24.0, white);
        } else if self.covered {
            icon::draw(cv, "ui/video", cx, cy, 24.0, white);
        } else if self.st.size.0 == 0 {
            lite_ui::feedback::spinner(cv, cx, cy, 24.0, 0.0, white);
        }
        let p = l.progress;
        fill_rrect(cv, p.0, p.1, p.2, p.3, p.3 / 2.0, th.color("control.slider_track"));
        let d = self.duration();
        if d > 0.0 {
            let w = p.2 * (self.position() / d).clamp(0.0, 1.0) as f32;
            if w > 0.0 {
                fill_rrect(cv, p.0, p.1, w, p.3, p.3 / 2.0, th.color("palette.accent"));
            }
        }
        let t = l.title;
        if t.2 > 20.0 {
            text.draw_fit(cv, &self.title(), t.0, t.1 + t.3 / 2.0 + 4.5, 13.0, Weight::Medium, th.color("palette.text"), t.2);
        }
        for (r, h) in &l.buttons {
            let name = match h {
                PHit::Play if self.playing() => "ui/pause",
                PHit::Play => "ui/play",
                _ => "ui/close",
            };
            IconButton::new(name).size(17.0).paint(cv, *r, hover(*h));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CORNERS: [Corner; 4] = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];

    #[test]
    fn the_box_stays_inside_every_window() {
        for (w, h) in [(320.0, 360.0), (400.0, 800.0), (980.0, 640.0), (1920.0, 1080.0)] {
            for size in [(0, 0), (1920, 1080), (1080, 1920), (3000, 400)] {
                for c in CORNERS {
                    let l = layout(w, h, size, c, None);
                    let b = l.bar;
                    assert!(b.0 >= 0.0 && b.1 >= 0.0 && b.0 + b.2 <= w && b.1 + b.3 <= h, "{w}x{h} {size:?} {c:?}: {b:?}");
                    assert!(l.title.2 > 20.0 && l.title.0 + l.title.2 <= l.buttons[0].0.0, "{w}x{h} {size:?}: no room for the title");
                    assert_eq!(Corner::nearest(b, w, h), c, "{w}x{h} {size:?}");
                }
            }
        }
    }

    #[test]
    fn a_dragged_box_does_not_leave_the_window() {
        let l = layout(980.0, 640.0, (16, 9), Corner::BottomRight, Some((-50.0, 9000.0)));
        assert_eq!(l.bar.0, 0.0);
        assert!(l.bar.1 + l.bar.3 <= 640.0);
    }

    #[test]
    fn a_press_is_a_click_until_it_moves() {
        let mut p = Player::new(1.0, String::new());
        p.layout_mini(980.0, 640.0);
        let c = p.lay.bar;
        p.mini_press(c.0 + 20.0, c.1 + 20.0);
        assert!(!p.mini_drag(c.0 + 22.0, c.1 + 21.0));
        assert!(p.mini_release(980.0, 640.0));
        p.mini_press(c.0 + 20.0, c.1 + 20.0);
        assert!(p.mini_drag(60.0, 90.0));
        p.layout_mini(980.0, 640.0);
        assert!(!p.mini_release(980.0, 640.0));
        assert_eq!(p.corner, Corner::TopLeft);
    }
}
