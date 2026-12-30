//! Places for widgets of a wanted size on a grid.

use crate::board::Place;

/// A widget: the room it wants, and the most it may take when there is some left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wish {
    pub want: (usize, usize),
    pub most: (usize, usize),
}

/// Each where it first fits, smaller when it must; `None`: no room. Then they grow into the
/// holes as far as they may.
pub fn lay(wishes: &[Wish], cols: usize, rows: usize) -> Vec<Option<Place>> {
    let mut grid = vec![false; cols * rows];
    let free = |g: &[bool], x: usize, y: usize, w: usize, h: usize| x + w <= cols && y + h <= rows && (y..y + h).all(|r| (x..x + w).all(|c| !g[r * cols + c]));
    let take = |g: &mut [bool], (x, y, w, h): Place| (y..y + h).for_each(|r| g[r * cols + x..r * cols + x + w].fill(true));
    let mut out: Vec<Option<Place>> = wishes
        .iter()
        .map(|k| {
            let (w, h) = k.want;
            let p = [(w, h), (w.min(1), h), (w, h.min(1)), (1, 1)].into_iter().find_map(|(w, h)| (0..rows).flat_map(|y| (0..cols).map(move |x| (x, y))).find(|&(x, y)| free(&grid, x, y, w, h)).map(|(x, y)| (x, y, w, h)));
            if let Some(p) = p {
                take(&mut grid, p);
            }
            p
        })
        .collect();
    for _ in 0..cols.max(rows) {
        for (k, p) in wishes.iter().zip(&mut out) {
            let Some((x, y, w, h)) = p.as_mut() else { continue };
            if *w < k.most.0 && free(&grid, *x + *w, *y, 1, *h) {
                *w += 1;
            } else if *h < k.most.1 && free(&grid, *x, *y + *h, *w, 1) {
                *h += 1;
            } else if *w < k.most.0 && *x > 0 && free(&grid, *x - 1, *y, 1, *h) {
                (*x, *w) = (*x - 1, *w + 1);
            } else {
                continue;
            }
            take(&mut grid, (*x, *y, *w, *h));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(want: (usize, usize), most: (usize, usize)) -> Wish {
        Wish { want, most }
    }

    #[test]
    fn a_full_day_fills_the_screen() {
        let one = w((1, 1), (2, 1));
        let all = [w((2, 2), (2, 3)), one, one, one, one, one, one, w((2, 1), (2, 1))];
        let p: Vec<Place> = lay(&all, 4, 3).into_iter().flatten().collect();
        assert_eq!(p, [(0, 0, 2, 2), (2, 0, 1, 1), (3, 0, 1, 1), (2, 1, 1, 1), (3, 1, 1, 1), (0, 2, 1, 1), (1, 2, 1, 1), (2, 2, 2, 1)]);
    }

    #[test]
    fn few_things_take_more_room_and_never_the_same() {
        for n in 1..12 {
            for (cols, rows) in [(4, 3), (2, 6), (3, 2)] {
                let all: Vec<Wish> = (0..n).map(|i| w(if i % 3 == 0 { (2, 1) } else { (1, 1) }, (2, 2))).collect();
                let mut g = vec![0; cols * rows];
                for (x, y, w, h) in lay(&all, cols, rows).into_iter().flatten() {
                    (y..y + h).for_each(|r| (x..x + w).for_each(|c| g[r * cols + c] += 1));
                }
                assert!(g.iter().all(|c| *c <= 1), "{n} on {cols}x{rows}");
                assert!(g.contains(&1));
            }
        }
        assert_eq!(lay(&[w((2, 1), (2, 2))], 4, 3), [Some((0, 0, 2, 2))]);
    }
}
