//! Where everything in the launcher goes, and what an arrow leads to.
//!
//! The search in large words at the top and, under it, what scrolls when there is no
//! room for all of it: the apps in lines of eight, then the settings and the files found
//! in two columns. A low screen has a tighter one, a narrow one four apps a line.

use lite_ui::theme::line;
use lite_ui::R;

/// The apps reach this far past the edge of the words, so that their icons line up.
const OUT: f32 = 14.0;
const WIDEST: f32 = 1080.0;
/// The two columns of what was found: the space between them, and a row's height.
const COLUMNS: f32 = 48.0;
pub const ROW_H: f32 = 58.6;
/// A heading's line, a name's line.
const HEADING: f32 = 18.8;

/// The measures of a screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub columns: usize,
    /// The words of the search: their size and their line.
    pub words: f32,
    words_h: f32,
    /// The round button at the end, and its icon.
    pub button: f32,
    pub button_icon: f32,
    pub icon: f32,
    /// From a cell's top to its icon, from there to the name, and from its bottom to the
    /// middle of the dot.
    pub over: f32,
    pub gap: f32,
    pub dot: f32,
    under: f32,
    /// Around a heading, and under the search.
    head_over: f32,
    head_under: f32,
    after_words: f32,
    side: f32,
    top: f32,
    bottom: f32,
}

impl Look {
    /// For a surface of `w` by `h` under a bar of `bar`.
    pub fn of(w: f32, h: f32, bar: f32) -> Look {
        let mut l = if h + bar <= 680.0 {
            Look { columns: 8, words: 38.0, words_h: 45.6, button: 40.0, button_icon: 20.0, icon: 36.0, over: 10.0, gap: 7.0, dot: 7.0, under: 14.0, head_over: 8.0, head_under: 2.0, after_words: 2.0, side: 32.0, top: 16.0, bottom: 12.0 }
        } else {
            Look { columns: 8, words: 54.0, words_h: 64.8, button: 48.0, button_icon: 24.0, icon: 48.0, over: 17.0, gap: 10.0, dot: 11.0, under: 20.0, head_over: 20.0, head_under: 8.0, after_words: 26.0, side: 32.0, top: 52.0, bottom: 40.0 }
        };
        if w <= 760.0 {
            (l.columns, l.words, l.words_h, l.side) = (4, 30.0, 36.0_f32.max(l.button), 20.0);
        }
        l
    }

    /// The height of an app's cell.
    pub fn cell(&self) -> f32 {
        self.over + self.icon + self.gap + line(HEADING) + self.under
    }
}

/// A heading, the row its words stand in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Heading {
    Open,
    All,
    Settings,
    Files,
}

/// What there is to show: the first `open` of `apps` apps are running ones with a
/// heading of their own (while nothing is searched); `settings` and `files` were found.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Counts {
    pub searching: bool,
    pub open: usize,
    pub apps: usize,
    pub settings: usize,
    pub files: usize,
}

/// The places on a surface of `size`. Those of the content are as if it did not scroll.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Grid {
    pub search: R,
    pub button: R,
    pub headings: Vec<(R, Heading)>,
    /// The apps, the settings and the files, in this order.
    pub tiles: Vec<R>,
    /// What scrolls: where it is seen, and how high it is.
    pub view: R,
    pub height: f32,
    /// Where the settings and files begin.
    pub found: f32,
}

pub fn lay_out(look: &Look, size: (f32, f32), n: Counts) -> Grid {
    let (w, h) = size;
    let wide = (w - 2.0 * look.side).min(WIDEST);
    let x = ((w - wide) / 2.0).round();
    let search = (x, look.top, wide, look.words_h);
    let button = (x + wide - look.button, look.top + (look.words_h - look.button) / 2.0, look.button, look.button);
    let mut g = Grid { search, button, ..Grid::default() };
    let words_end = look.top + look.words_h;
    let headed = !n.searching && n.apps > 0;
    // The larger of the two spaces, as between two headings.
    let mut y = words_end + if headed { look.after_words.max(look.head_over) } else { look.after_words };
    let top = words_end + look.after_words.min(2.0);
    let heading = |g: &mut Grid, x: f32, w: f32, y: f32, h: Heading| {
        g.headings.push(((x, y, w, line(HEADING)), h));
        y + line(HEADING) + look.head_under
    };
    let cell = ((wide + 2.0 * OUT) / look.columns as f32, look.cell());
    let apps = |g: &mut Grid, y: f32, count: usize| {
        for i in 0..count {
            g.tiles.push((x - OUT + (i % look.columns) as f32 * cell.0, y + (i / look.columns) as f32 * cell.1, cell.0, cell.1));
        }
        y + count.div_ceil(look.columns) as f32 * cell.1
    };
    if headed {
        for (count, h) in [(n.open, Heading::Open), (n.apps - n.open, Heading::All)] {
            if count > 0 {
                y = if g.headings.is_empty() { y } else { y + look.head_over };
                y = heading(&mut g, x, wide, y, h);
                y = apps(&mut g, y, count);
            }
        }
    } else {
        y = apps(&mut g, y, n.apps);
    }
    g.found = y;
    let one = look.columns < 8;
    let column = if one { wide } else { (wide - COLUMNS) / 2.0 };
    let (mut cx, start) = (x, if n.apps > 0 { y + look.head_over } else { y });
    let mut from = start;
    for (count, h) in [(n.settings, Heading::Settings), (n.files, Heading::Files)] {
        if count == 0 {
            continue;
        }
        let mut ry = heading(&mut g, cx, column, from, h);
        for _ in 0..count {
            g.tiles.push((cx, ry, column, line(ROW_H)));
            ry += line(ROW_H);
        }
        y = y.max(ry);
        if one {
            from = ry + look.head_over;
        } else {
            cx += column + COLUMNS;
        }
    }
    g.view = (0.0, top, w, (h - top).max(0.0));
    g.height = y + look.bottom - top;
    g
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Up,
    Down,
    Left,
    Right,
}

/// The tile an arrow leads to from `at`: up and down the nearest one of the next line, left
/// and right the one beside it, else the one before or after it.
pub fn step(tiles: &[R], at: usize, way: Way) -> usize {
    let Some(from) = tiles.get(at) else { return 0 };
    let mid = |r: &R| (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
    let (cx, cy) = mid(from);
    let others = || tiles.iter().enumerate().filter(move |(i, _)| *i != at);
    match way {
        Way::Up | Way::Down => {
            // How far on a tile lies, the distance of its line first.
            let far = |r: &R| if way == Way::Down { mid(r).1 - cy } else { cy - mid(r).1 };
            let beyond = |r: &R| far(r) > (from.3 + r.3) / 2.0 - 2.0;
            let Some(next) = others().filter(|(_, r)| beyond(r)).map(|(_, r)| far(r)).min_by(f32::total_cmp) else { return at };
            // Those of that line, where a row is lower than an app.
            let near = others().filter(|(_, r)| beyond(r) && far(r) < next + 12.0);
            near.min_by(|a, b| (mid(a.1).0 - cx).abs().total_cmp(&(mid(b.1).0 - cx).abs())).map_or(at, |(i, _)| i)
        }
        Way::Left | Way::Right => {
            let side = if way == Way::Right { 1.0 } else { -1.0 };
            let beside = others().filter(|(_, r)| (mid(r).1 - cy).abs() < 4.0 && (mid(r).0 - cx) * side > 1.0);
            let next = if way == Way::Right { (at + 1).min(tiles.len() - 1) } else { at.saturating_sub(1) };
            beside.min_by(|a, b| (mid(a.1).0 - cx).abs().total_cmp(&(mid(b.1).0 - cx).abs())).map_or(next, |(i, _)| i)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: R, b: R) -> bool {
        [a.0 - b.0, a.1 - b.1, a.2 - b.2, a.3 - b.3].iter().all(|d| d.abs() < 0.6)
    }

    #[test]
    fn a_large_screen_has_the_places_of_the_design() {
        let look = Look::of(1536.0, 924.0, 36.0);
        let g = lay_out(&look, (1536.0, 924.0), Counts { open: 3, apps: 27, ..Counts::default() });
        assert!(near(g.search, (228.0, 52.0, 1080.0, 64.8)));
        assert!(near(g.button, (1260.0, 60.4, 48.0, 48.0)));
        assert!(near(g.headings[0].0, (228.0, 142.8, 1080.0, 18.8)));
        assert!(near(g.tiles[0], (214.0, 169.6, 138.5, 113.8)));
        assert!((g.headings[1].0 .1 - 303.5).abs() < 0.6);
        assert!(near(g.tiles[3], (214.0, 330.3, 138.5, 113.8)));
        let g = lay_out(&look, (1536.0, 924.0), Counts { searching: true, apps: 1, settings: 1, files: 2, ..Counts::default() });
        assert_eq!(g.headings.len(), 2);
        assert!((g.tiles[0].1 - 142.8).abs() < 0.6);
        assert!((g.headings[0].0 .1 - 276.6).abs() < 0.6);
        assert!(near(g.tiles[1], (228.0, 303.5, 516.0, 58.6)));
        assert!(near(g.tiles[2], (792.0, 303.5, 516.0, 58.6)));
    }

    #[test]
    fn a_low_screen_shows_the_whole_grid() {
        let look = Look::of(1024.0, 564.0, 36.0);
        let g = lay_out(&look, (1024.0, 564.0), Counts { open: 3, apps: 27, ..Counts::default() });
        assert!(near(g.search, (32.0, 16.0, 960.0, 45.6)));
        assert!(near(g.button, (952.0, 18.8, 40.0, 40.0)));
        assert!(near(g.tiles[0], (18.0, 90.4, 123.5, 85.8)));
        assert!(near(g.tiles[3], (18.0, 205.1, 123.5, 85.8)));
        assert!(g.height <= g.view.3, "{} in {}", g.height, g.view.3);
        let g = lay_out(&look, (1024.0, 564.0), Counts { searching: true, apps: 1, settings: 1, files: 1, ..Counts::default() });
        assert!((g.tiles[0].1 - 63.6).abs() < 0.6 && (g.tiles[1].1 - 178.3).abs() < 0.6);
        assert!((g.tiles[2].0 - 536.0).abs() < 0.6);
    }

    #[test]
    fn a_narrow_screen_has_one_column() {
        let look = Look::of(400.0, 700.0, 30.0);
        let g = lay_out(&look, (400.0, 700.0), Counts { searching: true, apps: 5, settings: 1, files: 2, ..Counts::default() });
        assert_eq!(g.tiles[4].0, g.tiles[0].0);
        assert!(g.tiles[6].0 == g.tiles[5].0 && g.tiles[6].1 > g.tiles[5].1);
        assert!(g.tiles.iter().all(|t| t.0 >= 0.0 && t.0 + t.2 <= 400.0));
    }

    #[test]
    fn nothing_is_nowhere() {
        let look = Look::of(1024.0, 570.0, 30.0);
        assert!(lay_out(&look, (1024.0, 570.0), Counts::default()).tiles.is_empty());
        // Only files: they are in the first column, right under the search.
        let g = lay_out(&look, (1024.0, 570.0), Counts { searching: true, files: 1, ..Counts::default() });
        assert_eq!((g.tiles[0].0, g.headings[0].1), (32.0, Heading::Files));
    }

    #[test]
    fn the_arrows_go_where_they_point() {
        let look = Look::of(1024.0, 570.0, 30.0);
        // Two running, ten others in lines of eight.
        let t = lay_out(&look, (1024.0, 570.0), Counts { open: 2, apps: 12, ..Counts::default() }).tiles;
        assert_eq!((step(&t, 0, Way::Right), step(&t, 1, Way::Right), step(&t, 2, Way::Left)), (1, 2, 1));
        assert_eq!((step(&t, 1, Way::Down), step(&t, 3, Way::Up)), (3, 1));
        assert_eq!((step(&t, 9, Way::Up), step(&t, 9, Way::Down)), (1, 11), "short lines: the nearest");
        assert_eq!((step(&t, 0, Way::Up), step(&t, 11, Way::Down), step(&t, 11, Way::Right), step(&t, 0, Way::Left)), (0, 11, 11, 0));
        // An app, two settings, three files.
        let t = lay_out(&look, (1024.0, 570.0), Counts { searching: true, apps: 1, settings: 2, files: 3, ..Counts::default() }).tiles;
        assert_eq!((step(&t, 0, Way::Down), step(&t, 1, Way::Right), step(&t, 4, Way::Left)), (1, 3, 2));
        assert_eq!((step(&t, 2, Way::Down), step(&t, 3, Way::Up)), (5, 0));
        assert_eq!(step(&[], 0, Way::Down), 0);
    }
}
