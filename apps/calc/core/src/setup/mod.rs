//! What a sheet is besides its cells: the color of its tab, the way it runs, lines that
//! fold away, protection, and the paper it goes on. Kept as the file has it, shown where it
//! shows, and written into the other format.

pub(crate) mod ods;
pub(crate) mod xlsx;

use std::collections::{BTreeMap, BTreeSet};

use crate::engine::Pos;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Setup {
    /// `#rrggbb`.
    pub tab: Option<String>,
    pub no_grid: bool,
    pub no_heads: bool,
    /// Its first column is on the right.
    pub leftward: bool,
    /// In percent, when it is not 100.
    pub zoom: Option<u32>,
    pub rows: Vec<Group>,
    pub cols: Vec<Group>,
    pub guard: Option<Guard>,
    pub paper: Option<Paper>,
    /// What of it is printed; all when empty.
    pub areas: Vec<(Pos, Pos)>,
    /// Rows and columns on every page, by index.
    pub each_rows: Option<(u32, u32)>,
    pub each_cols: Option<(u32, u32)>,
    /// Rows and columns a new page begins with, by index.
    pub row_breaks: BTreeSet<u32>,
    pub col_breaks: BTreeSet<u32>,
}

impl Setup {
    /// What of a sheet read again from the other format is not as it was; groups side by
    /// side are one in an .xlsx.
    pub fn told(&self, o: &Setup) -> Option<String> {
        let lines = |g: &[Group]| {
            let d: BTreeMap<u32, u8> = g.iter().flat_map(|g| (g.from..=g.to).take(5000).map(|i| (i, g.depth))).fold(BTreeMap::new(), |mut m, (i, d)| {
                let e = m.entry(i).or_insert(0);
                *e = d.max(*e);
                m
            });
            (d, g.iter().filter(|g| g.folded).flat_map(|g| (g.from..=g.to).take(5000)).collect::<BTreeSet<_>>())
        };
        let near = |a: f32, b: f32| (a - b).abs() < 0.1;
        let paper = |a: &Paper, b: &Paper| {
            // Pages that are as the others say nothing.
            let tidy = |p: &Paper| {
                let mut p = p.clone();
                for side in [&mut p.above, &mut p.below] {
                    let [all, rest @ ..] = side;
                    for b in rest.iter_mut().filter(|b| **b == *all || all.is_none() && b.as_ref().is_some_and(is_blank)) {
                        *b = None;
                    }
                }
                p
            };
            let (a, b) = (&tidy(a), &tidy(b));
            // Without words their place says nothing.
            let words = |p: &Paper, above: bool| if above { p.above.iter().any(Option::is_some) } else { p.below.iter().any(Option::is_some) };
            let same = near(a.size.0, b.size.0) && near(a.size.1, b.size.1) && a.margins.iter().zip(&b.margins).all(|m| near(*m.0, *m.1)) && (near(a.head, b.head) || !words(a, true) || a.head > a.margins[0]) && (near(a.foot, b.foot) || !words(a, false) || a.foot > a.margins[1]);
            // Letter by letter: the ends of lines have no look to see.
            let said = |p: &Paper| -> Vec<Vec<(String, Letters)>> {
                p.above.iter().chain(&p.below).flat_map(|b| b.iter().flatten()).map(|part| part.iter().flat_map(|p| match &p.what {
                    What::Text(t) => t.chars().map(|c| (c.to_string(), if c == '\n' { Letters::default() } else { p.look.clone() })).collect(),
                    w => vec![(format!("{w:?}"), p.look.clone())],
                }).collect()).collect()
            };
            let words = said(a) == said(b);
            let mut b = b.clone();
            (b.size, b.margins, b.head, b.foot) = (a.size, a.margins, a.head, a.foot);
            (b.above, b.below) = (a.above.clone(), a.below.clone());
            same && words && *a == b
        };
        let guard = |g: &Option<Guard>| g.as_ref().map(|g| g.hash);
        let list = [
            (self.tab != o.tab, "tab"),
            ((self.no_grid, self.no_heads, self.leftward, self.zoom) != (o.no_grid, o.no_heads, o.leftward, o.zoom), "view"),
            (lines(&self.rows) != lines(&o.rows), "groups of rows"),
            (lines(&self.cols) != lines(&o.cols), "groups of columns"),
            (guard(&self.guard) != guard(&o.guard), "protection"),
            (self.areas != o.areas, "printed areas"),
            ((self.each_rows, self.each_cols) != (o.each_rows, o.each_cols), "lines on every page"),
            ((&self.row_breaks, &self.col_breaks) != (&o.row_breaks, &o.col_breaks), "breaks"),
            // A file that says nothing of its paper gets the usual one.
            (match (&self.paper, &o.paper) { (Some(a), Some(b)) => !paper(a, b), (a, _) => a.is_some() }, "paper"),
        ];
        let what: Vec<&str> = list.iter().filter(|l| l.0).map(|l| l.1).collect();
        (!what.is_empty()).then(|| format!("{}: {self:?} now {o:?}", what.join(", ")))
    }
}

/// Lines that fold away together, by index.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub from: u32,
    pub to: u32,
    /// How many it is within, itself counted.
    pub depth: u8,
    pub folded: bool,
}

/// The groups of lines at these depths; `closed`: whether what is between two lines is.
pub(crate) fn groups(depths: &BTreeMap<u32, u8>, closed: &dyn Fn(u32, u32) -> bool) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    let mut open: Vec<Group> = Vec::new();
    let mut last = None;
    let mut close = |open: &mut Vec<Group>, depth: usize| {
        while open.len() > depth {
            let mut g = open.pop().expect("a group");
            g.folded = closed(g.from, g.to);
            out.push(g);
        }
    };
    for (i, d) in depths.iter().filter(|d| *d.1 > 0) {
        close(&mut open, if last.is_some_and(|l: u32| l + 1 == *i) { usize::from(*d) } else { 0 });
        while open.len() < usize::from(*d) {
            open.push(Group { from: *i, to: *i, depth: open.len() as u8 + 1, folded: false });
        }
        open.iter_mut().for_each(|g| g.to = *i);
        last = Some(*i);
    }
    close(&mut open, 0);
    out.sort_by_key(|g| (g.from, g.depth));
    out
}

/// How deep line `i` is in groups.
pub(crate) fn depth(list: &[Group], i: u32) -> u8 {
    list.iter().filter(|g| (g.from..=g.to).contains(&i)).map(|g| g.depth).max().unwrap_or(0)
}

/// A protected sheet: only its cells that say so may be typed in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Guard {
    /// The old hash of a password, which both formats know.
    pub hash: Option<u16>,
    /// The attributes of a newer one, as an .xlsx has them.
    pub strong: Vec<(String, String)>,
    /// What else may not be done, or may, by the names of an .xlsx.
    pub not: BTreeMap<String, bool>,
}

/// What a protected sheet lets nobody do unless it says so; of the rest it is the reverse.
const FORBIDDEN: [&str; 11] = ["formatCells", "formatColumns", "formatRows", "insertColumns", "insertRows", "insertHyperlinks", "deleteColumns", "deleteRows", "sort", "autoFilter", "pivotTables"];

impl Guard {
    pub(crate) fn forbids(&self, what: &str) -> bool {
        self.not.get(what).copied().unwrap_or(FORBIDDEN.contains(&what))
    }

    /// Whether the other format has no place for its password, or for what may be done.
    pub fn loses(&self, to_ods: bool) -> (bool, bool) {
        if to_ods { ods::loses(self) } else { (self.strong.iter().any(|k| k.0.starts_with("table:")), false) }
    }

    /// Only what is not as usual is noted.
    pub(crate) fn usual(&mut self) {
        self.not.retain(|k, v| FORBIDDEN.contains(&k.as_str()) != *v);
    }
}

/// `210mm` in millimeters.
pub(crate) fn length(v: &str) -> Option<f32> {
    let cut = v.find(|c: char| c.is_ascii_alphabetic())?;
    let k = match &v[cut..] {
        "mm" => 1.0,
        "cm" => 10.0,
        "in" => 25.4,
        "pt" => 25.4 / 72.0,
        "px" => 25.4 / 96.0,
        _ => return None,
    };
    Some(v[..cut].trim().parse::<f32>().ok()? * k)
}

/// The page a sheet is printed on, in millimeters.
#[derive(Debug, Clone, PartialEq)]
pub struct Paper {
    /// As it is turned.
    pub size: (f32, f32),
    /// Left, top, right and bottom, up to the cells.
    pub margins: [f32; 4],
    /// From the edge of the paper to what is written above and below.
    pub head: f32,
    pub foot: f32,
    /// In percent.
    pub scale: Option<u32>,
    /// As many pages across and down at most; 0: as many as it takes.
    pub fit: Option<(u32, u32)>,
    pub middle: (bool, bool),
    pub grid: bool,
    pub heads: bool,
    /// Pages go across before they go down.
    pub across: bool,
    /// The number of the first page.
    pub first: Option<u32>,
    /// What is above and below: on every page, on even ones and on the first when those
    /// have their own.
    pub above: [Option<Band>; 3],
    pub below: [Option<Band>; 3],
}

impl Default for Paper {
    fn default() -> Paper {
        Paper { size: (210.0, 297.0), margins: [17.78, 19.05, 17.78, 19.05], head: 7.62, foot: 7.62, scale: None, fit: None, middle: (false, false), grid: false, heads: false, across: false, first: None, above: Default::default(), below: Default::default() }
    }
}

/// Left, middle and right.
pub type Band = [Vec<Piece>; 3];

#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub what: What,
    pub look: Letters,
}

#[derive(Debug, Clone, PartialEq)]
pub enum What {
    Text(String),
    Page,
    Pages,
    Date,
    Time,
    /// The name of the file, its folder, of the sheet.
    File,
    Folder,
    Sheet,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Letters {
    pub b: bool,
    pub i: bool,
    pub u: bool,
    pub s: bool,
    /// In points.
    pub size: Option<f32>,
    pub font: Option<String>,
    pub color: Option<String>,
    /// 1 above the line, -1 below it.
    pub raised: i8,
}

pub(crate) fn is_blank(b: &Band) -> bool {
    b.iter().flatten().all(|p| matches!(&p.what, What::Text(t) if t.is_empty()))
}

impl Paper {
    /// What is above (or below) page number `n`.
    pub fn band(&self, above: bool, first: bool, n: u32) -> Option<&Band> {
        let list = if above { &self.above } else { &self.below };
        let own = if first { &list[2] } else if n % 2 == 0 { &list[1] } else { &None };
        own.as_ref().or(list[0].as_ref()).filter(|b| !is_blank(b))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::workbook::Workbook;

    pub fn sample() -> Workbook {
        let mut wb = Workbook::default();
        let s = &mut wb.sheets[0];
        for r in 1..=12 {
            s.cells.insert(format!("A{r}"), format!("{r}"));
        }
        s.hidden_rows.extend([4, 5]);
        let text = |t: &str, look: Letters| Piece { what: What::Text(t.into()), look };
        let bold = Letters { b: true, size: Some(14.0), font: Some("Liberation Serif".into()), color: Some("#c00000".into()), ..Default::default() };
        s.setup = Setup {
            tab: Some("#ff8800".into()),
            no_grid: true,
            leftward: true,
            zoom: Some(85),
            rows: vec![Group { from: 1, to: 7, depth: 1, folded: false }, Group { from: 3, to: 4, depth: 2, folded: true }],
            cols: vec![Group { from: 1, to: 2, depth: 1, folded: false }],
            guard: Some(Guard { hash: Some(0xcc1a), strong: Vec::new(), not: [("insertRows".to_string(), false)].into() }),
            paper: Some(Paper {
                size: (297.0, 210.0),
                margins: [10.0, 25.0, 12.0, 20.0],
                head: 8.0,
                foot: 9.0,
                fit: Some((1, 0)),
                middle: (true, false),
                grid: true,
                across: true,
                first: Some(3),
                above: [Some([vec![text("1 & only\nsecond line", bold.clone())], vec![Piece { what: What::Sheet, look: Letters::default() }], Vec::new()]), None, None],
                below: [Some([Vec::new(), vec![text("Page ", Letters::default()), Piece { what: What::Page, look: Letters { i: true, ..Default::default() } }, text(" / ", Letters::default()), Piece { what: What::Pages, look: Letters::default() }], vec![Piece { what: What::File, look: Letters { u: true, ..Default::default() } }]]), None, Some([Vec::new(), vec![Piece { what: What::Date, look: Letters::default() }], Vec::new()])],
                ..Default::default()
            }),
            areas: vec![(Pos { row: 1, col: 0 }, Pos { row: 10, col: 3 })],
            each_rows: Some((0, 1)),
            each_cols: Some((0, 0)),
            row_breaks: [9].into(),
            col_breaks: [3].into(),
            ..Default::default()
        };
        // Pages that are apart are so above and below.
        let p = s.setup.paper.as_mut().unwrap();
        p.above[2] = p.above[0].clone();
        wb.guard = Some(Guard { hash: Some(0x1234), ..Default::default() });
        wb
    }

    pub fn same(a: &Setup, b: &Setup) {
        let (mut a, mut b) = (a.clone(), b.clone());
        let near = |x: &mut Option<Paper>, y: &mut Option<Paper>| {
            if let (Some(x), Some(y)) = (x, y) {
                let mut pairs = vec![(x.size.0, &mut y.size.0), (x.size.1, &mut y.size.1), (x.head, &mut y.head), (x.foot, &mut y.foot)];
                pairs.extend(x.margins.iter().copied().zip(&mut y.margins));
                pairs.into_iter().filter(|(a, b)| (a - **b).abs() < 0.05).for_each(|(a, b)| *b = a);
            }
        };
        near(&mut a.paper, &mut b.paper);
        assert_eq!(a, b);
    }

    #[test]
    fn a_sheet_keeps_its_setup_in_both_formats() {
        let wb = sample();
        let x = crate::xlsx::import(&crate::xlsx::export(&wb).unwrap()).unwrap();
        same(&wb.sheets[0].setup, &x.sheets[0].setup);
        assert_eq!(x.guard, wb.guard);
        let o = crate::ods_io::import(&crate::ods_io::export(&x).unwrap()).unwrap();
        same(&wb.sheets[0].setup, &o.sheets[0].setup);
        assert_eq!(o.guard, wb.guard);
        assert_eq!(o.sheets[0].hidden_rows, wb.sheets[0].hidden_rows);
        assert_eq!(o.sheets[0].cells, wb.sheets[0].cells);
    }

    #[test]
    fn lines_are_grouped_by_their_depth() {
        let g = groups(&[(1, 1), (2, 2), (3, 2), (4, 1), (6, 1)].into(), &|_, to| to + 1 == 4);
        let all: Vec<_> = g.iter().map(|g| (g.from, g.to, g.depth, g.folded)).collect();
        assert_eq!(all, [(1, 4, 1, false), (2, 3, 2, true), (6, 6, 1, false)]);
        assert_eq!((depth(&g, 2), depth(&g, 4), depth(&g, 5)), (2, 1, 0));
    }

    #[test]
    fn the_first_page_may_have_its_own_words() {
        let p = sample().sheets[0].setup.paper.clone().unwrap();
        assert_eq!(p.band(false, true, 3).unwrap()[1][0].what, What::Date);
        assert_eq!(p.band(false, false, 4).unwrap()[1].len(), 4);
        assert_eq!(p.band(true, true, 3), p.above[0].as_ref());
    }
}
