//! The styles of tables: what the cells of a table look like where they say nothing
//! themselves. A file has styles of its own or names one every program knows.

use std::collections::HashMap;

use roxmltree::{Document, Node};

use crate::engine::{ref_name, Pos};
use crate::eval::Table;
use crate::rules::Dress;
use crate::workbook::{Borders, CellFormat, Workbook};
use crate::xlsx::{attr, child, children, css, read_side, tinted, Theme, NS_MAIN};

/// Parts of a table, the one that counts most first.
const PARTS: [&str; 13] = [
    "firstHeaderCell", "lastHeaderCell", "firstTotalCell", "lastTotalCell", "headerRow", "totalRow", "firstColumn", "lastColumn",
    "firstRowStripe", "secondRowStripe", "firstColumnStripe", "secondColumnStripe", "wholeTable",
];

/// The look of a part: what its cells look like, with the lines around it, and those
/// between its rows and columns.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Part {
    pub dress: Dress,
    pub across: Option<String>,
    pub down: Option<String>,
}

/// A style, and which of its parts a table shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Style {
    /// By their place in [`PARTS`]; a stripe is as many rows or columns wide.
    parts: Vec<(usize, u32, Part)>,
    first: bool,
    last: bool,
    rows: bool,
    cols: bool,
}

type Area = (Pos, Pos);

impl Style {
    fn part(&self, n: usize) -> Option<&(usize, u32, Part)> {
        self.parts.iter().find(|p| p.0 == n)
    }

    /// How cell `p` of `t` looks by it.
    pub fn at(&self, t: &Table, p: Pos) -> Dress {
        let (a, b) = t.area;
        let (top, low) = (a.row + u32::from(t.head), b.row.saturating_sub(u32::from(t.total)));
        let line = |row: u32| (Pos { row, col: a.col }, Pos { row, col: b.col });
        let cell = |row: u32, col: u32| (Pos { row, col }, Pos { row, col });
        let column = |col: u32| (Pos { row: a.row, col }, Pos { row: b.row, col });
        // The stripe `p` is in: whether of the second kind, and where it begins and ends.
        let stripe = |at: u32, n: usize| {
            let wide = |n: usize| self.part(n).map_or(1, |p| p.1.max(1));
            let (one, two) = (wide(n), wide(n + 1));
            let (turn, rest) = (at / (one + two) * (one + two), at % (one + two));
            if rest < one { (n, turn, turn + one - 1) } else { (n + 1, turn + one, turn + one + two - 1) }
        };
        let body = (top..=low).contains(&p.row);
        let of = |n: usize| -> Option<Area> {
            match n {
                0 => (t.head && self.first).then(|| cell(a.row, a.col)),
                1 => (t.head && self.last).then(|| cell(a.row, b.col)),
                2 => (t.total && self.first).then(|| cell(b.row, a.col)),
                3 => (t.total && self.last).then(|| cell(b.row, b.col)),
                4 => t.head.then(|| line(a.row)),
                5 => t.total.then(|| line(b.row)),
                6 => self.first.then(|| column(a.col)),
                7 => self.last.then(|| column(b.col)),
                8 | 9 if self.rows && body => {
                    let (k, from, to) = stripe(p.row - top, 8);
                    (k == n).then_some((Pos { row: top + from, col: a.col }, Pos { row: (top + to).min(low), col: b.col }))
                }
                10 | 11 if self.cols && body => {
                    let (k, from, to) = stripe(p.col - a.col, 10);
                    (k == n).then_some((Pos { row: top, col: a.col + from }, Pos { row: low, col: (a.col + to).min(b.col) }))
                }
                12 => Some(t.area),
                _ => None,
            }
        };
        let mut out = Dress::default();
        let mut lines = Borders::default();
        for (n, _, part) in &self.parts {
            let Some((x, y)) = of(*n).filter(|r| (r.0.row..=r.1.row).contains(&p.row) && (r.0.col..=r.1.col).contains(&p.col)) else { continue };
            let b = part.dress.border.clone().unwrap_or_default();
            let side = |own: &mut Option<String>, edge: bool, outer: Option<String>, inner: &Option<String>| {
                if own.is_none() {
                    *own = if edge { outer } else { inner.clone() };
                }
            };
            side(&mut lines.top, p.row == x.row, b.top, &part.across);
            side(&mut lines.bottom, p.row == y.row, b.bottom, &part.across);
            side(&mut lines.left, p.col == x.col, b.left, &part.down);
            side(&mut lines.right, p.col == y.col, b.right, &part.down);
            out.under(&Dress { border: None, ..part.dress.clone() });
        }
        // Black is what text and lines are anyway.
        for l in [&mut lines.top, &mut lines.right, &mut lines.bottom, &mut lines.left].into_iter().flatten() {
            if let Some(n) = l.strip_suffix(" #000000") {
                *l = n.to_string();
            }
        }
        out.color = out.color.filter(|c| c != "#000000");
        out.border = (!lines.is_empty()).then_some(lines);
        out
    }
}

/// What a cell says of itself, over what its table does.
fn over(own: Option<&CellFormat>, table: &Dress) -> CellFormat {
    let mut f = own.cloned().unwrap_or_default();
    let mut top = Dress::of(&f);
    if let (Some(o), Some(t)) = (&mut top.border, &table.border) {
        for (a, b) in [(&mut o.top, &t.top), (&mut o.right, &t.right), (&mut o.bottom, &t.bottom), (&mut o.left, &t.left)] {
            if a.is_none() {
                a.clone_from(b);
            }
        }
    }
    top.under(table);
    top.on(&mut f);
    f
}

/// So many cells of tables get a look of their own in a file of the other format.
const CELLS_MAX: usize = 300_000;

impl Workbook {
    /// The style of the table cell `p` is in, and how it makes it look.
    pub fn banded(&self, sheet: usize, p: Pos, own: Option<&CellFormat>) -> Option<CellFormat> {
        let name = &self.sheets.get(sheet)?.name;
        let t = self.tables.iter().find(|t| t.style.is_some() && t.sheet == *name && (t.area.0.row..=t.area.1.row).contains(&p.row) && (t.area.0.col..=t.area.1.col).contains(&p.col))?;
        let d = t.style.as_ref()?.at(t, p);
        (d != Dress::default()).then(|| over(own, &d)).filter(|f| !f.is_empty())
    }

    pub fn has_banding(&self) -> bool {
        self.tables.iter().any(|t| t.style.is_some())
    }

    /// Gives the cells of its tables the look they have by their style, for a format
    /// without such styles.
    pub fn bake(&mut self) {
        let mut left = CELLS_MAX;
        for i in 0..self.sheets.len() {
            let areas: Vec<Area> = self.tables.iter().filter(|t| t.style.is_some() && t.sheet == self.sheets[i].name).map(|t| t.area).collect();
            for (a, b) in areas {
                for row in a.row..=b.row {
                    for col in a.col..=b.col {
                        if left == 0 {
                            break;
                        }
                        left -= 1;
                        let (p, k) = (Pos { row, col }, ref_name(Pos { row, col }));
                        if let Some(f) = self.banded(i, p, self.sheets[i].look(&k)) {
                            self.sheets[i].set_look(&k, Some(f));
                        }
                    }
                }
            }
        }
        self.tables.iter_mut().for_each(|t| t.style = None);
    }
}

// ---------- Reading ----------

/// The styles a file has of its own, by their name.
pub(crate) fn styles(text: &str, theme: &Theme, dresses: &[Dress]) -> HashMap<String, Vec<(usize, u32, Part)>> {
    let mut out = HashMap::new();
    let Some(doc) = text.contains("tableStyleElement").then(|| Document::parse(text).ok()).flatten() else { return out };
    let root = doc.root_element();
    let own = crate::xlsx::palette(&root);
    let dxfs: Vec<Node> = child(&root, NS_MAIN, "dxfs").map(|l| children(&l, NS_MAIN, "dxf").collect()).unwrap_or_default();
    for s in child(&root, NS_MAIN, "tableStyles").iter().flat_map(|l| children(l, NS_MAIN, "tableStyle")) {
        let mut parts: Vec<(usize, u32, Part)> = children(&s, NS_MAIN, "tableStyleElement")
            .filter_map(|e| {
                let n = PARTS.iter().position(|p| Some(*p) == attr(&e, "type"))?;
                let i = attr(&e, "dxfId")?.parse::<usize>().ok()?;
                let line = |name: &str| child(dxfs.get(i)?, NS_MAIN, "border").and_then(|b| read_side(&b, &[name], theme, &own));
                let wide = attr(&e, "size").and_then(|v| v.parse().ok()).unwrap_or(1);
                Some((n, wide, Part { dress: dresses.get(i)?.clone(), across: line("horizontal"), down: line("vertical") }))
            })
            .collect();
        parts.sort_by_key(|p| p.0);
        out.insert(attr(&s, "name").unwrap_or("").to_string(), parts);
    }
    out
}

/// The style a table's part asks for.
pub(crate) fn of(table: &Node, own: &HashMap<String, Vec<(usize, u32, Part)>>, theme: &Theme) -> Option<Style> {
    let s = child(table, NS_MAIN, "tableStyleInfo")?;
    let name = attr(&s, "name")?;
    let on = |k: &str| matches!(attr(&s, k), Some("1" | "true"));
    let parts = own.get(name).cloned().or_else(|| known(name, theme))?;
    Some(Style { parts, first: on("showFirstColumn"), last: on("showLastColumn"), rows: on("showRowStripes"), cols: on("showColumnStripes") })
}

/// One of the styles that files only name: `TableStyleMedium2` and the like, seven colors
/// of one drawing after the other.
fn known(name: &str, theme: &Theme) -> Option<Vec<(usize, u32, Part)>> {
    let rest = name.strip_prefix("TableStyle")?;
    let cut = rest.find(|c: char| c.is_ascii_digit())?;
    let (kind, n) = (&rest[..cut], rest[cut..].parse::<usize>().ok()?.checked_sub(1)?);
    let (group, i) = (n / 7, n % 7);
    let accent = |i: usize| if i == 0 { theme.named("dk1").unwrap_or(0) } else { theme.named(&format!("accent{i}")).unwrap_or(0) };
    let c = accent(i);
    // Black is lightened by other steps than colors are.
    let light = |c: u32, i: usize, t: f64| css(tinted(c, if i > 0 { t } else if t > 0.7 { 0.85 } else if t > 0.5 { 0.65 } else { 0.25 }));
    let (plain, pale, mid, soft) = (css(c), light(c, i, 0.8), light(c, i, 0.6), light(c, i, 0.4));
    let (white, black) = (css(theme.named("lt1")?), css(theme.named("dk1")?));
    let part = |fill: Option<&str>, color: Option<&str>, bold: bool| Part { dress: Dress { fill: fill.map(str::to_string), color: color.map(str::to_string), b: bold.then_some(true), ..Dress::default() }, ..Part::default() };
    let side = |w: &str, c: &str| Some(format!("{w} {c}"));
    // Sides: top, right, bottom, left, across, down.
    let lined = |mut p: Part, l: [Option<String>; 6]| {
        let [top, right, bottom, left, across, down] = l;
        let b = Borders { top, right, bottom, left };
        p.dress.border = (!b.is_empty()).then_some(b);
        (p.across, p.down) = (across, down);
        p
    };
    let all = |w: &str, c: &str| [0; 6].map(|_| side(w, c));
    let ends = |w: &str, c: &str| [side(w, c), None, side(w, c), None, None, None];
    let above = |w: &str, c: &str| [side(w, c), None, None, None, None, None];
    let under = |w: &str, c: &str| [None, None, side(w, c), None, None, None];
    let bold = || part(None, None, true);
    let on = |fill: &str| part(Some(fill), Some(&white), true);
    // The whole, the head, the totals, the first and last column, every other row and column.
    let (whole, head, total, edge, stripe) = match (kind, group) {
        ("Light", 0) => {
            let ink = if i == 0 { black.clone() } else { css(tinted(c, -0.25)) };
            (lined(part(None, Some(&ink), false), ends("thin", &plain)), lined(part(None, Some(&ink), true), under("thin", &plain)), lined(part(None, Some(&ink), true), above("thin", &plain)), bold(), part(Some(&pale), None, false))
        }
        ("Light", 1) => {
            let [a, b, d, e, ..] = all("thin", &plain);
            (lined(part(None, None, false), [a, b, d, e, None, None]), on(&plain), lined(bold(), above("medium", &plain)), bold(), lined(part(None, None, false), ends("thin", &plain)))
        }
        ("Light", 2) => (lined(part(None, None, false), all("thin", &plain)), lined(bold(), under("medium", &plain)), lined(bold(), above("medium", &plain)), bold(), part(Some(&pale), None, false)),
        ("Medium", 0) => {
            let edge = if i == 0 { &plain } else { &soft };
            let [a, b, d, e, across, _] = all("thin", edge);
            (lined(part(None, None, false), [a, b, d, e, across, None]), on(&plain), lined(bold(), above("medium", &plain)), bold(), part(Some(&pale), None, false))
        }
        ("Medium", 1) => (lined(part(Some(&pale), None, false), all("thin", &white)), lined(on(&plain), under("thick", &white)), lined(on(&plain), above("thick", &white)), on(&plain), part(Some(&mid), None, false)),
        ("Medium", 2) => (lined(part(None, None, false), ends("medium", &black)), lined(on(&plain), under("medium", &black)), lined(bold(), above("medium", &black)), on(&plain), part(Some(&css(tinted(theme.named("lt1")?, -0.15))), None, false)),
        ("Medium", 3) => (lined(part(Some(&pale), None, false), all("thin", &soft)), bold(), lined(bold(), above("medium", &plain)), bold(), part(Some(&mid), None, false)),
        ("Dark", 0) => {
            let (body, deep) = if i == 0 { (css(tinted(c, 0.45)), css(tinted(c, 0.25))) } else { (plain.clone(), css(tinted(c, -0.25))) };
            let foot = if i == 0 { css(tinted(c, 0.15)) } else { css(tinted(c, -0.5)) };
            (part(Some(&body), Some(&white), false), lined(on(&black), under("medium", &white)), lined(on(&foot), above("medium", &white)), part(Some(&deep), Some(&white), true), part(Some(&deep), None, false))
        }
        ("Dark", 1) if i < 4 => {
            // The head in one color, the rest in the one before it.
            let (h, b) = ([0, 2, 4, 6][i], [0, 1, 3, 5][i]);
            (part(Some(&light(accent(b), b, 0.8)), None, false), on(&css(accent(h))), lined(bold(), above("medium", &black)), bold(), part(Some(&light(accent(b), b, 0.6)), None, false))
        }
        _ => return None,
    };
    Some(vec![(4, 1, head), (5, 1, total), (6, 1, edge.clone()), (7, 1, edge), (8, 1, stripe.clone()), (10, 1, stripe), (12, 1, whole)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::parse_ref;
    use crate::workbook::Sheet;
    use std::sync::Arc;

    fn table(style: Style, total: bool) -> Table {
        Table { name: "T".into(), sheet: "S".into(), area: (parse_ref("B2").unwrap(), parse_ref("D6").unwrap()), head: true, total, filtered: false, columns: Vec::new(), style: Some(Arc::new(style)) }
    }

    fn style(name: &str) -> Style {
        Style { parts: known(name, &Theme::default()).unwrap(), rows: true, ..Style::default() }
    }

    #[test]
    fn stripes_begin_under_the_head() {
        let t = table(style("TableStyleMedium2"), true);
        let at = |k: &str| t.style.as_ref().unwrap().at(&t, parse_ref(k).unwrap());
        assert_eq!((at("B2").fill.as_deref(), at("B2").color.as_deref(), at("B2").b), (Some("#4f81bd"), Some("#ffffff"), Some(true)));
        assert_eq!((at("C3").fill, at("C4").fill, at("C5").fill), (Some("#dce6f2".into()), None, Some("#dce6f2".into())));
        // The totals are no stripe and have a line above.
        assert_eq!((at("C6").fill, at("C6").b, at("C6").border.unwrap().top), (None, Some(true), Some("medium #4f81bd".into())));
        // Lines at the sides only at the sides.
        assert_eq!((at("B3").border.unwrap().left.is_some(), at("C3").border.unwrap().left.is_some()), (true, false));
        for (kind, n) in [("Light", 21), ("Medium", 28), ("Dark", 11)] {
            assert!((1..=n).all(|i| known(&format!("TableStyle{kind}{i}"), &Theme::default()).is_some()));
            assert!(known(&format!("TableStyle{kind}{}", n + 1), &Theme::default()).is_none());
        }
    }

    #[test]
    fn a_cell_that_says_something_wins() {
        let mut s = Sheet::named("S");
        s.formats.insert("C3".into(), CellFormat { fill: Some("#ff0000".into()), ..Default::default() }.into());
        let mut wb = Workbook { sheets: vec![s], tables: vec![table(style("TableStyleMedium2"), false)], ..Default::default() };
        let of = |wb: &Workbook, k: &str| wb.banded(0, parse_ref(k).unwrap(), wb.sheets[0].look(k));
        assert_eq!(of(&wb, "C3").unwrap().fill.as_deref(), Some("#ff0000"));
        assert_eq!(of(&wb, "A1"), None);
        let was = ["B2", "C3", "D5", "C6"].map(|k| of(&wb, k));
        wb.bake();
        assert_eq!(["B2", "C3", "D5", "C6"].map(|k| wb.sheets[0].look(k).cloned()), was);
        assert!(!wb.has_banding());
    }

    #[test]
    fn styles_of_the_file() {
        let theme = Theme::default();
        let xml = format!("<styleSheet xmlns=\"{NS_MAIN}\"><dxfs count=\"2\"><dxf><font><b/></font><border><left style=\"thin\"><color rgb=\"FF112233\"/></left><vertical style=\"thin\"><color rgb=\"FF445566\"/></vertical></border></dxf><dxf><fill><patternFill><bgColor rgb=\"FFABCDEF\"/></patternFill></fill></dxf></dxfs><tableStyles><tableStyle name=\"Mine\"><tableStyleElement type=\"wholeTable\" dxfId=\"0\"/><tableStyleElement type=\"firstRowStripe\" size=\"2\" dxfId=\"1\"/></tableStyle></tableStyles></styleSheet>");
        let looks = crate::rules::xlsx::Looks::read(&xml, &theme);
        let own = styles(&xml, &theme, looks.dresses());
        let info = format!("<table xmlns=\"{NS_MAIN}\"><tableStyleInfo name=\"Mine\" showRowStripes=\"1\"/></table>");
        let t = table(of(&Document::parse(&info).unwrap().root_element(), &own, &theme).unwrap(), false);
        let at = |k: &str| t.style.as_ref().unwrap().at(&t, parse_ref(k).unwrap());
        assert_eq!([at("B3").fill, at("B4").fill, at("B5").fill, at("B6").fill], [Some("#abcdef".into()), Some("#abcdef".into()), None, Some("#abcdef".into())]);
        assert_eq!((at("B3").border.unwrap().left, at("C3").border.unwrap().left), (Some("thin #112233".into()), Some("thin #445566".into())));
    }
}
