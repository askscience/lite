//! The screen to record: the compositor's layout through `wlr-screencopy`
//! (crates/shiny-wlcapture), the protocol sway, SwayFX and every wlroots
//! compositor offer.
//!
//! The copy lives in a memfd shared with the compositor: no pixels on the
//! socket. One copy request stays in flight per output and the compositor
//! answers it only when something changed, with the damaged rectangles, so
//! an idle screen costs nothing. The compositor draws the pointer into the
//! frames when the recording wants it.

use std::time::Duration;

use shiny_wlcapture::{Area, Capture};

use crate::{Rect, Result};

pub struct Screen(Capture);

/// What changed since the last look.
pub enum Changes {
    None,
    Rects(Vec<Rect>),
}

impl Screen {
    /// Open the session's screen; `cursor` puts the pointer into frames.
    pub fn open(cursor: bool) -> Result<Self> {
        let mut cap = Capture::open(cursor)?;
        // The first picture, whole: damage only reports what changes later.
        cap.snapshot()?;
        Ok(Screen(cap))
    }

    pub fn available() -> bool {
        shiny_wlcapture::available()
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.0.width, self.0.height)
    }

    /// Changed areas since the previous call (never blocks).
    pub fn changes(&mut self) -> Result<Changes> {
        let rects: Vec<Rect> = self.0.poll(Duration::ZERO)?.into_iter().map(|a| Rect::new(a.x, a.y, a.w, a.h)).filter(|r| !r.is_empty()).collect();
        Ok(if rects.is_empty() { Changes::None } else { Changes::Rects(merge(rects)) })
    }

    /// As [`Screen::changes`], waiting up to `timeout` for something to change.
    pub fn wait(&mut self, timeout: Duration) -> Result<Vec<Rect>> {
        Ok(self.0.poll(timeout)?.into_iter().map(|a| Rect::new(a.x, a.y, a.w, a.h)).filter(|r| !r.is_empty()).collect())
    }

    /// Every pixel of the layout as packed BGRX rows of `bounds().w * 4` bytes.
    pub fn pixels(&self) -> &[u8] {
        self.0.pixels()
    }

    /// `r` (inside the screen) as packed BGRX, `r.w * 4` bytes a row.
    pub fn grab(&mut self, r: Rect) -> Result<&[u8]> {
        Ok(self.0.region(Area::new(r.x, r.y, r.w, r.h)))
    }
}

/// Few distant spots stay apart (each grabbed alone); anything else becomes
/// its bounding box (LiteAura's rule).
pub fn merge(rects: Vec<Rect>) -> Vec<Rect> {
    let bbox = rects.iter().fold(Rect::default(), |a, r| a.union(r));
    let sum: u64 = rects.iter().map(Rect::area).sum();
    if rects.len() <= 4 && sum * 2 < bbox.area() {
        rects
    } else {
        vec![bbox]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_distant_spots_apart() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(1000, 1000, 10, 10);
        assert_eq!(merge(vec![a, b]).len(), 2);
        let c = Rect::new(5, 0, 10, 10);
        assert_eq!(merge(vec![a, c]), vec![Rect::new(0, 0, 15, 10)]);
    }
}
