//! Sparklines: small charts in a cell, of the numbers of some others. Excel keeps them in
//! an extension of the sheet, LibreOffice in one of its table, with the same words spelled
//! another way.

use std::collections::BTreeMap;

use roxmltree::Node;

use crate::chart::{self, Cells};
use crate::engine::{parse_range, parse_ref, quote_sheet, ref_name, Pos, Value, MAX_ROWS};
use crate::ods_io::{range_address, NS_CALCEXT};
use crate::workbook::{clean_color, xml_escape, Workbook};
use crate::xlsx::{attr, child, color_of, Theme, NS_MAIN};

const NS_X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const NS_XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";
const URI: &str = "{05C60535-1F16-4fd2-B633-F4F36F0B64E0}";

/// How a group is drawn: the word of an .xlsx, that of an .ods, and what goes without saying.
const HOW: [(&str, &str, &str); 16] = [
    ("type", "type", "line"),
    ("lineWeight", "line-width", "0.75"),
    ("displayEmptyCellsAs", "display-empty-cells-as", "zero"),
    ("markers", "markers", "0"),
    ("high", "high", "0"),
    ("low", "low", "0"),
    ("first", "first", "0"),
    ("last", "last", "0"),
    ("negative", "negative", "0"),
    ("displayXAxis", "display-x-axis", "0"),
    ("displayHidden", "display-hidden", "0"),
    ("minAxisType", "min-axis-type", "individual"),
    ("maxAxisType", "max-axis-type", "individual"),
    ("rightToLeft", "right-to-left", "0"),
    ("manualMin", "manual-min", ""),
    ("manualMax", "manual-max", ""),
];
/// In the order an .xlsx has them.
const COLORS: [(&str, &str); 8] = [("colorSeries", "color-series"), ("colorNegative", "color-negative"), ("colorAxis", "color-axis"), ("colorMarkers", "color-markers"), ("colorFirst", "color-first"), ("colorLast", "color-last"), ("colorHigh", "color-high"), ("colorLow", "color-low")];
/// The most points one draws.
const POINTS: usize = 1000;

/// Those that look the same.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sparks {
    /// By the words of an .xlsx, those that go without saying left out.
    pub how: BTreeMap<&'static str, String>,
    pub colors: BTreeMap<&'static str, String>,
    /// The cell each is in, and the cells it draws; without a name those of its own sheet.
    pub list: Vec<(Pos, Option<Cells>)>,
}

impl Sparks {
    fn word(&self, k: &str) -> &str {
        self.how.get(k).map(String::as_str).unwrap_or_else(|| HOW.iter().find(|h| h.0 == k).map_or("", |h| h.2))
    }

    fn on(&self, k: &str) -> bool {
        self.word(k) == "1"
    }

    fn note(&mut self, i: usize, v: &str) {
        let v = match v {
            "true" => "1",
            "false" => "0",
            v if i == 1 => v.trim_end_matches(|c: char| c.is_ascii_alphabetic()),
            v => v,
        };
        if v != HOW[i].2 {
            self.how.insert(HOW[i].0, v.to_string());
        }
    }

    pub(super) fn follow(&mut self, old: &str, new: Option<&str>) {
        for (_, c) in &mut self.list {
            if c.as_ref().is_some_and(|c| !c.0.is_empty() && c.0.eq_ignore_ascii_case(old)) {
                match new {
                    Some(n) => c.as_mut().expect("cells").0 = n.into(),
                    None => *c = None,
                }
            }
        }
    }
}

pub fn read_xlsx(root: &Node, theme: &Theme, own: &str) -> Vec<Sparks> {
    let mut out = Vec::new();
    for g in child(root, NS_MAIN, "extLst").iter().flat_map(|e| e.descendants()).filter(|n| n.has_tag_name((NS_X14, "sparklineGroup"))) {
        let mut s = Sparks::default();
        for (i, h) in HOW.iter().enumerate() {
            if let Some(v) = attr(&g, h.0) {
                s.note(i, v);
            }
        }
        for (k, _) in COLORS {
            if let Some(c) = color_of(g.children().find(|n| n.has_tag_name((NS_X14, k))), theme, &[]) {
                s.colors.insert(k, c);
            }
        }
        for one in g.descendants().filter(|n| n.has_tag_name((NS_X14, "sparkline"))) {
            let text = |k: &str| one.children().find(|n| n.has_tag_name((NS_XM, k))).and_then(|n| n.text()).map(str::trim);
            let Some(at) = text("sqref").and_then(|r| parse_ref(r.split(':').next()?)) else { continue };
            s.list.push((at, text("f").and_then(|f| chart::cells(f, own))));
        }
        if !s.list.is_empty() {
            out.push(s);
        }
    }
    out
}

/// The extension of a sheet that holds them.
pub fn write_xlsx(list: &[Sparks], own: &str) -> String {
    let mut out = String::new();
    for s in list {
        let how: String = HOW.iter().filter_map(|h| Some(format!(" {}=\"{}\"", h.0, xml_escape(s.how.get(h.0)?)))).collect();
        let colors: String = COLORS.iter().filter_map(|c| Some(format!("<x14:{} rgb=\"FF{}\"/>", c.0, s.colors.get(c.0)?.trim_start_matches('#').to_uppercase()))).collect();
        let each: String = s
            .list
            .iter()
            .map(|(at, c)| {
                let f = c.as_ref().map_or(String::new(), |(on, (a, b))| {
                    let to = if a == b { ref_name(*a) } else { format!("{}:{}", ref_name(*a), ref_name(*b)) };
                    format!("<xm:f>{}</xm:f>", xml_escape(&format!("{}!{to}", quote_sheet(if on.is_empty() { own } else { on }))))
                });
                format!("<x14:sparkline>{f}<xm:sqref>{}</xm:sqref></x14:sparkline>", ref_name(*at))
            })
            .collect();
        out.push_str(&format!("<x14:sparklineGroup{how}>{colors}<x14:sparklines>{each}</x14:sparklines></x14:sparklineGroup>"));
    }
    if out.is_empty() {
        return out;
    }
    format!("<ext xmlns:x14=\"{NS_X14}\" uri=\"{URI}\"><x14:sparklineGroups xmlns:xm=\"{NS_XM}\">{out}</x14:sparklineGroups></ext>")
}

pub fn read_ods(table: &Node, own: &str) -> Vec<Sparks> {
    let mut out = Vec::new();
    let Some(groups) = table.children().find(|n| n.has_tag_name((NS_CALCEXT, "sparkline-groups"))) else { return out };
    for g in groups.children().filter(|n| n.has_tag_name((NS_CALCEXT, "sparkline-group"))) {
        let mut s = Sparks::default();
        for (i, h) in HOW.iter().enumerate() {
            if let Some(v) = g.attribute((NS_CALCEXT, h.1)) {
                s.note(i, v);
            }
        }
        for (k, o) in COLORS {
            if let Some(c) = g.attribute((NS_CALCEXT, o)).and_then(clean_color) {
                s.colors.insert(k, c);
            }
        }
        for one in g.descendants().filter(|n| n.has_tag_name((NS_CALCEXT, "sparkline"))) {
            let Some(at) = one.attribute((NS_CALCEXT, "cell-address")).and_then(|a| parse_range(&crate::ods_chart::plain_range(a)?.1, MAX_ROWS)) else { continue };
            let mut c = one.attribute((NS_CALCEXT, "data-range")).and_then(chart::there);
            if let Some(c) = c.as_mut().filter(|c| c.0.eq_ignore_ascii_case(own)) {
                c.0.clear();
            }
            s.list.push((at.0, c));
        }
        if !s.list.is_empty() {
            out.push(s);
        }
    }
    out
}

/// What the end of a table holds of them.
pub fn write_ods(list: &[Sparks], own: &str) -> String {
    let mut out = String::new();
    for (i, s) in list.iter().enumerate() {
        let how: String = HOW
            .iter()
            .filter_map(|h| {
                let v = s.how.get(h.0)?;
                let v = match h.0 {
                    "lineWeight" => format!("{v}pt"),
                    _ if h.2 == "0" => (if v == "1" { "true" } else { "false" }).into(),
                    _ => v.clone(),
                };
                Some(format!(" calcext:{}=\"{}\"", h.1, xml_escape(&v)))
            })
            .collect();
        let colors: String = COLORS.iter().filter_map(|c| Some(format!(" calcext:{}=\"{}\"", c.1, s.colors.get(c.0)?))).collect();
        // These two are always said there.
        let said = |k: &str, o: &str| if s.how.contains_key(k) { String::new() } else { format!(" calcext:{o}=\"{}\"", s.word(k)) };
        let cell = |p: Pos| range_address(own, p, p).split(':').next().unwrap_or_default().to_string();
        let each: String = s
            .list
            .iter()
            .map(|(at, c)| {
                let from = c.as_ref().map_or(String::new(), |(on, (a, b))| format!(" calcext:data-range=\"{}\"", xml_escape(&range_address(if on.is_empty() { own } else { on }, *a, *b))));
                format!("<calcext:sparkline calcext:cell-address=\"{}\"{from}/>", xml_escape(&cell(*at)))
            })
            .collect();
        out.push_str(&format!("<calcext:sparkline-group calcext:id=\"{{00000000-0000-4000-8000-{:012X}}}\"{}{}{how}{colors}><calcext:sparklines>{each}</calcext:sparklines></calcext:sparkline-group>", i + 1, said("type", "type"), said("displayEmptyCellsAs", "display-empty-cells-as")));
    }
    if out.is_empty() { out } else { format!("<calcext:sparkline-groups>{out}</calcext:sparkline-groups>") }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Line,
    Column,
    /// Up for more than 0, down for less.
    Sides,
}

/// One worked out: heights go from 0 to 1.
#[derive(Debug, Clone, PartialEq)]
pub struct Spark {
    pub kind: Kind,
    /// The points, with a color of their own for those that stand out; nothing where there is
    /// no number.
    pub points: Vec<Option<(f32, Option<String>)>>,
    /// Where 0 is, and the color of the line there.
    pub zero: f32,
    pub axis: Option<String>,
    pub color: String,
    /// In points.
    pub weight: f32,
    /// Lines go on over the gaps.
    pub over: bool,
}

/// The numbers one draws, empty cells as its group says.
fn numbers(wb: &Workbook, values: &[BTreeMap<String, Value>], si: usize, s: &Sparks, c: &Cells) -> Vec<Option<f64>> {
    let on = if c.0.is_empty() { Some(si) } else { wb.sheets.iter().position(|x| x.name.eq_ignore_ascii_case(&c.0)) };
    let Some((on, sheet)) = on.and_then(|i| Some((i, wb.sheets.get(i)?))) else { return Vec::new() };
    let mut hidden = sheet.hidden_rows.clone();
    if sheet.filter.is_some() {
        hidden.extend(crate::workbook::hidden_rows(sheet, &values[on]));
    }
    let all = s.on("displayHidden");
    let zero = s.word("displayEmptyCellsAs") == "zero";
    let (a, b) = c.1;
    let mut out: Vec<Option<f64>> = (a.row..=b.row)
        .flat_map(|row| (a.col..=b.col).map(move |col| Pos { row, col }))
        .take(POINTS)
        .filter(|p| all || !(hidden.contains(&p.row) || sheet.hidden_cols.contains(&p.col)))
        .map(|p| match values[on].get(&ref_name(p)) {
            Some(Value::Number(n)) => Some(*n),
            None | Some(Value::Empty) if zero => Some(0.0),
            _ => None,
        })
        .collect();
    if s.on("rightToLeft") {
        out.reverse();
    }
    out
}

/// The one in the cell `p` of sheet `si`.
pub fn drawn(wb: &Workbook, values: &[BTreeMap<String, Value>], si: usize, p: Pos) -> Option<Spark> {
    let (s, cells) = wb.sheets.get(si)?.extras.sparks.iter().find_map(|s| Some((s, s.list.iter().find(|l| l.0 == p)?.1.as_ref()?)))?;
    let list = numbers(wb, values, si, s, cells);
    let ends = |v: &[Option<f64>]| v.iter().flatten().fold(None, |e: Option<(f64, f64)>, n| Some(e.map_or((*n, *n), |e| (e.0.min(*n), e.1.max(*n)))));
    let own = ends(&list)?;
    let shared = (s.word("minAxisType") == "group" || s.word("maxAxisType") == "group").then(|| s.list.iter().filter_map(|l| ends(&numbers(wb, values, si, s, l.1.as_ref()?))).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))).flatten().unwrap_or(own);
    let end = |axis: &str, set: &str, own: f64, shared: f64| match s.word(axis) {
        "group" => shared,
        "custom" => s.word(set).parse::<f64>().ok().filter(|v| v.is_finite()).unwrap_or(own),
        _ => own,
    };
    let (mut lo, mut hi) = (end("minAxisType", "manualMin", own.0, shared.0), end("maxAxisType", "manualMax", own.1, shared.1));
    let kind = match s.word("type") {
        "column" => Kind::Column,
        "stacked" => Kind::Sides,
        _ => Kind::Line,
    };
    if kind != Kind::Line && hi <= lo {
        // All the same: they stand on 0.
        (lo, hi) = (lo.min(0.0), hi.max(0.0));
    }
    let part = |v: f64| if hi > lo { ((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32 } else { 0.5 };
    let color = |k: &str| s.colors.get(k).cloned();
    let (first, last) = (list.iter().position(Option::is_some), list.iter().rposition(Option::is_some));
    let points = list
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let v = (*v)?;
            // The first that goes for it says how it looks.
            let marks = [("high", "colorHigh", v == own.1), ("low", "colorLow", v == own.0), ("first", "colorFirst", Some(i) == first), ("last", "colorLast", Some(i) == last), ("negative", "colorNegative", v < 0.0), ("markers", "colorMarkers", kind == Kind::Line)];
            let own = marks.iter().find(|m| m.2 && s.on(m.0)).map(|m| color(m.1).unwrap_or_else(|| "#d00000".into()));
            match kind {
                Kind::Sides if v == 0.0 => None,
                Kind::Sides => Some((if v > 0.0 { 1.0 } else { 0.0 }, own)),
                _ => Some((part(v), own)),
            }
        })
        .collect();
    let zero = if kind == Kind::Sides { 0.5 } else { part(0.0) };
    let crossed = kind == Kind::Sides || (own.0 < 0.0 && own.1 > 0.0);
    Some(Spark {
        kind,
        points,
        zero: if kind == Kind::Column && lo > 0.0 { 0.0 } else { zero },
        axis: (s.on("displayXAxis") && crossed).then(|| color("colorAxis").unwrap_or_else(|| "#000000".into())),
        color: color("colorSeries").unwrap_or_else(|| "#376092".into()),
        weight: s.word("lineWeight").parse().ok().filter(|w: &f32| w.is_finite()).unwrap_or(0.75).clamp(0.25, 12.0),
        over: s.word("displayEmptyCellsAs") == "span",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Pos {
        parse_ref(s).unwrap()
    }

    fn sample() -> Workbook {
        let mut wb = Workbook::default();
        for (k, v) in [("A1", "2"), ("B1", "-2"), ("D1", "6"), ("A2", "1"), ("B2", "1"), ("C2", "1")] {
            wb.sheets[0].cells.insert(k.into(), v.into());
        }
        wb.sheets.push(crate::workbook::Sheet::named("Two & more"));
        let how = |l: &[(&'static str, &str)]| l.iter().map(|(k, v)| (*k, v.to_string())).collect::<BTreeMap<_, _>>();
        wb.sheets[0].extras.sparks = vec![
            Sparks { how: how(&[("displayEmptyCellsAs", "gap"), ("negative", "1"), ("last", "1"), ("displayXAxis", "1"), ("lineWeight", "1.5")]), colors: how(&[("colorSeries", "#112233"), ("colorNegative", "#ff0000"), ("colorLast", "#00ff00")]), list: vec![(at("F1"), Some((String::new(), (at("A1"), at("D1")))))] },
            Sparks { how: how(&[("type", "column")]), colors: BTreeMap::new(), list: vec![(at("F2"), Some((String::new(), (at("A2"), at("C2"))))), (at("F3"), Some(("Two & more".into(), (at("A1"), at("A9")))))] },
        ];
        wb
    }

    #[test]
    fn they_are_written_in_both_formats() {
        let wb = sample();
        let back = crate::xlsx::import(&crate::xlsx::export(&wb).unwrap()).unwrap();
        assert_eq!(back.sheets[0].extras.sparks, wb.sheets[0].extras.sparks);
        let back = crate::ods_io::import(&crate::ods_io::export(&wb).unwrap()).unwrap();
        assert_eq!(back.sheets[0].extras.sparks, wb.sheets[0].extras.sparks);
    }

    #[test]
    fn they_draw_their_numbers() {
        let mut wb = sample();
        let v = wb.evaluate();
        let s = drawn(&wb, &v, 0, at("F1")).unwrap();
        assert_eq!(s.points, [Some((0.5, None)), Some((0.0, Some("#ff0000".into()))), None, Some((1.0, Some("#00ff00".into())))]);
        assert_eq!((s.kind, s.zero, s.weight, s.axis.is_some()), (Kind::Line, 0.25, 1.5, true));
        let s = drawn(&wb, &v, 0, at("F2")).unwrap();
        assert_eq!((s.zero, s.points[0].clone()), (0.0, Some((1.0, None))));
        assert_eq!(drawn(&wb, &v, 0, at("F9")), None);
        wb.rename_sheet(1, "Three").unwrap();
        assert_eq!(wb.sheets[0].extras.sparks[1].list[1].1.as_ref().unwrap().0, "Three");
    }
}
