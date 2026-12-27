//! The cards of a page in two columns, or in one where there is no room for two.
//! Each card has its side; in one column they follow each other as they are drawn.

use lite_ui::layout::GROUP_GAP;
use lite_ui::parts::TILE_GAP;

/// The least a page is wide for two columns.
const TWO: f32 = 700.0;

pub struct Cols {
    x: [f32; 2],
    pub w: f32,
    y: [f32; 2],
    two: bool,
}

impl Cols {
    /// The columns of a page `w` wide at `x`, from `y` down.
    pub fn new(x: f32, w: f32, y: f32) -> Cols {
        let two = w >= TWO;
        let cw = if two { ((w - TILE_GAP) / 2.0).floor() } else { w };
        Cols { x: [x, if two { x + w - cw } else { x }], w: cw, y: [y; 2], two }
    }

    fn side(&self, side: usize) -> usize {
        if self.two { side } else { 0 }
    }

    /// Where the next card of `side` goes: x, width, y.
    pub fn at(&self, side: usize) -> (f32, f32, f32) {
        let i = self.side(side);
        (self.x[i], self.w, self.y[i])
    }

    /// A card of `side` ended at `end`.
    pub fn put(&mut self, side: usize, end: f32) {
        self.next(side, end + GROUP_GAP);
    }

    /// The next card of `side` starts at `y`.
    pub fn next(&mut self, side: usize, y: f32) {
        let i = self.side(side);
        self.y[i] = y;
    }

    /// Where the page ends.
    pub fn end(&self) -> f32 {
        self.y[0].max(self.y[1]) - GROUP_GAP
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_columns_become_one_in_a_narrow_window() {
        let mut c = Cols::new(34.0, 932.0, 100.0);
        assert_eq!(c.at(0), (34.0, 459.0, 100.0));
        assert_eq!(c.at(1), (507.0, 459.0, 100.0));
        c.put(0, 300.0);
        c.put(1, 200.0);
        assert_eq!((c.at(0).2, c.at(1).2, c.end()), (312.0, 212.0, 300.0));
        let mut c = Cols::new(20.0, 350.0, 100.0);
        c.put(0, 300.0);
        c.put(1, 500.0);
        assert_eq!((c.at(0), c.end()), ((20.0, 350.0, 512.0), 500.0));
    }
}
