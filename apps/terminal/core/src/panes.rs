//! A tab's panes: a binary tree of splits (LiteAura's `web/panes.js`). A leaf
//! is one pane (one shell); a split puts two subtrees side by side (`Row`,
//! "split right") or one over the other (`Col`, "split down"). Closing a pane
//! gives its room to its sibling, so the tree never holds an empty branch.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    /// Side by side.
    Row,
    /// Top and bottom.
    Col,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Layout {
    Pane(u32),
    Split { dir: Dir, a: Box<Layout>, b: Box<Layout> },
}

/// A rectangle: x, y, width, height.
pub type Rect = (f32, f32, f32, f32);

/// Space between two panes, pixels.
pub const GAP: f32 = 6.0;

impl Layout {
    /// Every pane, in reading order (left to right, top to bottom).
    pub fn leaves(&self) -> Vec<u32> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<u32>) {
        match self {
            Layout::Pane(p) => out.push(*p),
            Layout::Split { a, b, .. } => {
                a.collect(out);
                b.collect(out);
            }
        }
    }

    pub fn contains(&self, pane: u32) -> bool {
        match self {
            Layout::Pane(p) => *p == pane,
            Layout::Split { a, b, .. } => a.contains(pane) || b.contains(pane),
        }
    }

    /// The tree with `target` split into it and `added`.
    pub fn split(self, target: u32, added: u32, dir: Dir) -> Layout {
        match self {
            Layout::Pane(p) if p == target => Layout::Split { dir, a: Box::new(Layout::Pane(p)), b: Box::new(Layout::Pane(added)) },
            Layout::Pane(p) => Layout::Pane(p),
            Layout::Split { dir: d, a, b } => Layout::Split { dir: d, a: Box::new(a.split(target, added, dir)), b: Box::new(b.split(target, added, dir)) },
        }
    }

    /// The tree without `target`; `None` when it was the last pane.
    pub fn remove(self, target: u32) -> Option<Layout> {
        match self {
            Layout::Pane(p) => (p != target).then_some(Layout::Pane(p)),
            Layout::Split { dir, a, b } => match (a.remove(target), b.remove(target)) {
                (Some(a), Some(b)) => Some(Layout::Split { dir, a: Box::new(a), b: Box::new(b) }),
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            },
        }
    }

    /// The pane after (`step` > 0) or before `current`, wrapping.
    pub fn neighbour(&self, current: u32, step: i32) -> Option<u32> {
        let list = self.leaves();
        let at = list.iter().position(|p| *p == current)?;
        let n = list.len() as i32;
        Some(list[((at as i32 + if step < 0 { -1 } else { 1 } + n) % n) as usize])
    }

    /// Each pane's rectangle in `r`, halves split evenly with [`GAP`] between.
    pub fn rects(&self, r: Rect, out: &mut Vec<(u32, Rect)>) {
        match self {
            Layout::Pane(p) => out.push((*p, r)),
            Layout::Split { dir, a, b } => {
                let (x, y, w, h) = r;
                match dir {
                    Dir::Row => {
                        let wa = ((w - GAP) / 2.0).floor();
                        a.rects((x, y, wa, h), out);
                        b.rects((x + wa + GAP, y, w - wa - GAP, h), out);
                    }
                    Dir::Col => {
                        let ha = ((h - GAP) / 2.0).floor();
                        a.rects((x, y, w, ha), out);
                        b.rects((x, y + ha + GAP, w, h - ha - GAP), out);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_closes() {
        let t = Layout::Pane(1).split(1, 2, Dir::Row).split(2, 3, Dir::Col);
        assert_eq!(t.leaves(), [1, 2, 3]);
        assert_eq!(t.neighbour(3, 1), Some(1));
        assert_eq!(t.neighbour(1, -1), Some(3));
        let t = t.remove(2).unwrap();
        assert_eq!(t, Layout::Split { dir: Dir::Row, a: Box::new(Layout::Pane(1)), b: Box::new(Layout::Pane(3)) });
        let t = t.remove(1).unwrap();
        assert_eq!(t, Layout::Pane(3));
        assert!(t.remove(3).is_none());
    }

    #[test]
    fn lays_out_rectangles() {
        let t = Layout::Pane(1).split(1, 2, Dir::Row).split(2, 3, Dir::Col);
        let mut out = Vec::new();
        t.rects((0.0, 0.0, 206.0, 106.0), &mut out);
        assert_eq!(out[0], (1, (0.0, 0.0, 100.0, 106.0)));
        assert_eq!(out[1], (2, (106.0, 0.0, 100.0, 50.0)));
        assert_eq!(out[2], (3, (106.0, 56.0, 100.0, 50.0)));
    }
}
