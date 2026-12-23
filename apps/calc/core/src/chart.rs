//! How the file a chart comes from draws it: which cells each of its lines reads, lines of
//! several kinds in one chart, what stands on what, colors. The plain fields of a
//! [`Chart`] name one block of cells; this holds until one of them is changed.

use std::collections::BTreeMap;
use std::sync::Arc;

use roxmltree::Node;

use crate::engine::{parse_range, quote_sheet, ref_name, Pos, MAX_ROWS};
use crate::ods_chart::address;
use crate::workbook::{clean_sheet_name, split_sheet, xml_escape, Chart, Workbook};
use crate::xlsx::{abs_ref, attr, chart_refs, child, unescaped, Theme, NS_A, NS_C};

/// Cells of a sheet; the one the chart is on has no name here.
pub type Cells = (String, (Pos, Pos));

pub const LINES_MAX: usize = 24;
pub const POINTS_MAX: usize = 500;

/// One line, set of bars or pie of a chart.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line {
    /// As [`Chart::kind`].
    pub kind: String,
    /// Where its name, the names of its places and its numbers are; what the file keeps
    /// of them counts for those without cells ([`crate::workbook::Drawn`]).
    pub name: Option<Cells>,
    pub places: Option<Cells>,
    pub numbers: Option<Cells>,
    pub color: Option<String>,
    /// Slices and bars with a color of their own, by their index.
    pub points: BTreeMap<u32, String>,
}

/// What was asked of the chart when it was read.
type Asked = (String, String, String, bool, bool);

#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    of: Asked,
    pub lines: Vec<Line>,
    pub stacked: bool,
    /// Each as its part of the whole.
    pub shares: bool,
    /// A pie with a hole.
    pub hole: bool,
    pub legend: bool,
    /// Lines that name their cells by something else than their address, until the names of
    /// the file are known: which line, which of its three, and what it says.
    asks: Vec<(usize, u8, String)>,
}

impl Default for Look {
    fn default() -> Look {
        Look { of: Asked::default(), lines: Vec::new(), stacked: false, shares: false, hole: false, legend: true, asks: Vec::new() }
    }
}

impl Look {
    /// What of a chart read again from the other format is not as it was.
    pub fn told(&self, o: &Look) -> Option<String> {
        let mut a = self.clone();
        a.of = o.of.clone();
        (a != *o).then(|| format!("{a:?} now {o:?}"))
    }
}

impl Chart {
    fn asked(&self) -> Asked {
        (self.kind.clone(), self.range.clone(), self.source.clone(), self.header, self.labels)
    }

    /// How its file draws it, while it is what it was there.
    pub fn look(&self) -> Option<&Look> {
        self.drawn.look.as_deref().filter(|l| l.of == self.asked())
    }

    pub fn set_look(&mut self, mut l: Look) {
        l.of = self.asked();
        self.drawn.look = Some(Arc::new(l));
    }

    /// How it is drawn: as its file does, or a line for each column of its cells.
    pub fn laid(&self, rows: u32) -> Look {
        if let Some(l) = self.look() {
            return l.clone();
        }
        let on = |p: (Pos, Pos)| Some((self.source.clone(), p));
        let mut out = Look::default();
        if let Some(r) = chart_refs(self, rows) {
            out.lines = r.series.into_iter().map(|(n, v)| Line { kind: self.kind.clone(), name: n.and_then(|n| on((n, n))), places: r.categories.and_then(on), numbers: on(v), ..Line::default() }).collect();
        } else {
            // Its cells are gone or in another file.
            out.lines = vec![Line { kind: self.kind.clone(), ..Line::default() }; self.drawn.series.len()];
        }
        out
    }

    /// Its lines read the sheet `old` by its new name, or not at all any more.
    pub(crate) fn lines_follow(&mut self, old: &str, new: Option<&str>) {
        let holds = self.look().is_some();
        if self.source.eq_ignore_ascii_case(old) && !old.is_empty() {
            self.source = new.unwrap_or(crate::workbook::NOWHERE).into();
            if new.is_none() {
                self.range.clear();
            }
        }
        let asked = self.asked();
        let Some(l) = &mut self.drawn.look else { return };
        let reads = |c: &Option<Cells>| c.as_ref().is_some_and(|c| !c.0.is_empty() && c.0.eq_ignore_ascii_case(old));
        if !(holds && l.of != asked) && !l.lines.iter().any(|l| reads(&l.name) || reads(&l.places) || reads(&l.numbers)) {
            return;
        }
        let l = Arc::make_mut(l);
        if holds {
            l.of = asked;
        }
        for c in l.lines.iter_mut().flat_map(|l| [&mut l.name, &mut l.places, &mut l.numbers]).filter(|c| reads(c)) {
            match new {
                Some(n) => c.as_mut().expect("cells").0 = n.into(),
                None => *c = None,
            }
        }
    }
}

impl Workbook {
    /// Charts that read cells by a name (`Book.xlsx!Prices`) read what it stands for, when
    /// that is an address or a column of a table.
    pub(crate) fn name_charts(&mut self) {
        if self.sheets.iter().flat_map(|s| &s.charts).all(|c| c.drawn.look.as_ref().is_none_or(|l| l.asks.is_empty())) {
            return;
        }
        let forms = crate::engine::Forms::new(self, true);
        let mut found = Vec::new();
        for (i, s) in self.sheets.iter().enumerate() {
            for (k, c) in s.charts.iter().enumerate() {
                for (line, part, f) in c.drawn.look.iter().flat_map(|l| &l.asks) {
                    let (on, name) = split_sheet(f);
                    let known = |n: &&crate::eval::Name| n.name.eq_ignore_ascii_case(name.trim());
                    let of = self.names.iter().filter(known).find(|n| n.sheet.is_some() && n.sheet == on).or_else(|| self.names.iter().filter(known).find(|n| n.sheet.is_none()));
                    let body = format!("={}", of.map_or(name, |n| n.body.as_str()));
                    let flat = forms.flat(&body, i, Pos { row: 1, col: 0 }).unwrap_or(body);
                    // Without a sheet it is on the one the table is on, which is this one.
                    found.extend(cells(&flat[1..], &s.name).map(|c| (i, k, *line, *part, c)));
                }
            }
        }
        drop(forms);
        for (i, k, line, part, c) in found {
            let Some(l) = self.sheets[i].charts[k].drawn.look.as_mut().and_then(|l| Arc::make_mut(l).lines.get_mut(line)) else { continue };
            *match part { 0 => &mut l.name, 1 => &mut l.places, _ => &mut l.numbers } = Some(c);
        }
        for c in self.sheets.iter_mut().flat_map(|s| &mut s.charts) {
            if let Some(l) = c.drawn.look.as_mut().filter(|l| !l.asks.is_empty()) {
                Arc::make_mut(l).asks.clear();
            }
        }
    }
}

// ---------- .xlsx ----------

/// `Sheet!$A$1:$A$9` as cells; `own` is the sheet the chart is on.
fn cells(f: &str, own: &str) -> Option<Cells> {
    let (on, range) = split_sheet(f);
    let on = on.map_or(String::new(), |s| clean_sheet_name(&unescaped(&s)).unwrap_or(s));
    if on.starts_with('[') || on == crate::workbook::NOWHERE {
        return None;
    }
    Some((if on.eq_ignore_ascii_case(own) { String::new() } else { on }, parse_range(range, MAX_ROWS)?))
}

/// The color a drawing fills with.
fn filled(n: &Node, theme: &Theme) -> Option<String> {
    let c = child(n, NS_A, "solidFill")?.children().find(Node::is_element)?;
    let v = attr(&c, "val");
    let mut c0 = match c.tag_name().name() {
        "srgbClr" => u32::from_str_radix(v?, 16).ok()?,
        "sysClr" => u32::from_str_radix(attr(&c, "lastClr")?, 16).ok()?,
        "schemeClr" => theme.named(v?)?,
        _ => return None,
    };
    let part = |k: &str| child(&c, NS_A, k).and_then(|m| attr(&m, "val")).and_then(|v| v.parse::<f64>().ok()).map(|v| v / 100_000.0);
    if let Some(m) = part("lumMod").or_else(|| part("shade")) {
        c0 = crate::xlsx::tinted(c0, (m - 1.0).clamp(-1.0, 0.0));
    }
    if let Some(o) = part("lumOff") {
        // It is added to the lightness, not taken of what is left of it.
        let l = f64::from(((c0 >> 16 & 255).max(c0 >> 8 & 255).max(c0 & 255)) + ((c0 >> 16 & 255).min(c0 >> 8 & 255).min(c0 & 255))) / 510.0;
        c0 = crate::xlsx::tinted(c0, (o / (1.0 - l).max(1e-6)).clamp(0.0, 1.0));
    }
    Some(crate::xlsx::css(c0))
}

fn shown(ser: &Node, line: bool, theme: &Theme) -> Option<String> {
    let p = child(ser, NS_C, "spPr")?;
    let own = || filled(&p, theme);
    let stroke = || child(&p, NS_A, "ln").and_then(|l| filled(&l, theme));
    if line { stroke().or_else(own) } else { own().or_else(stroke) }
}

/// The kind of a group of lines of a plot area; nothing for those drawn as pictures.
pub fn kind_of(group: &Node) -> Option<&'static str> {
    Some(match group.tag_name().name() {
        "barChart" | "bar3DChart" if child(group, NS_C, "barDir").and_then(|d| attr(&d, "val")) == Some("bar") => "bar",
        "barChart" | "bar3DChart" => "column",
        "lineChart" | "line3DChart" => "line",
        "areaChart" | "area3DChart" => "area",
        "pieChart" | "pie3DChart" | "doughnutChart" | "ofPieChart" => "pie",
        _ => return None,
    })
}

/// The lines of a plot area as the file has them, each with its element.
pub fn read_xlsx<'a, 'i>(chart: &Node<'a, 'i>, own: &str, theme: &Theme) -> (Look, Vec<Node<'a, 'i>>) {
    let mut out = Look { legend: child(chart, NS_C, "legend").is_some(), ..Look::default() };
    let mut from = Vec::new();
    let Some(plot) = child(chart, NS_C, "plotArea") else { return (out, from) };
    for (g, kind) in plot.children().filter_map(|g| Some((g, kind_of(&g)?))) {
        let how = child(&g, NS_C, "grouping").and_then(|d| attr(&d, "val"));
        out.stacked |= matches!(how, Some("stacked" | "percentStacked"));
        out.shares |= how == Some("percentStacked");
        out.hole |= g.tag_name().name() == "doughnutChart";
        for s in g.children().filter(|n| n.has_tag_name((NS_C, "ser"))) {
            if out.lines.len() >= LINES_MAX {
                break;
            }
            let n = out.lines.len();
            let mut at = |k: u8, part: &str| {
                let p = child(&s, NS_C, part)?;
                let f = p.descendants().find(|n| n.has_tag_name((NS_C, "f")))?.text()?;
                let found = cells(f, own);
                if found.is_none() {
                    out.asks.push((n, k, f.to_string()));
                }
                found
            };
            let (name, places, numbers) = (at(0, "tx"), at(1, "cat"), at(2, "val"));
            let points = s.children().filter(|n| n.has_tag_name((NS_C, "dPt"))).filter_map(|p| Some((child(&p, NS_C, "idx").and_then(|i| attr(&i, "val"))?.parse().ok()?, shown(&p, false, theme)?))).take(POINTS_MAX).collect();
            out.lines.push(Line { kind: kind.into(), name, places, numbers, color: shown(&s, kind == "line", theme), points });
            from.push(s);
        }
    }
    (out, from)
}

fn fill(c: &str) -> String {
    format!("<a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill>", c.trim_start_matches('#').to_uppercase())
}

/// The plot area of a chart's part, without its axes: the groups of lines.
pub fn plot_xlsx(sheet: &str, c: &Chart, l: &Look) -> String {
    let area = |(on, (a, b)): &Cells| {
        let q = quote_sheet(if on.is_empty() { c.on(sheet) } else { on });
        xml_escape(&if a == b { format!("{q}!{}", abs_ref(*a)) } else { format!("{q}!{}:{}", abs_ref(*a), abs_ref(*b)) })
    };
    // Lines read from the file name the sheet they are on themselves.
    let own = c.look().is_some();
    let area = |k: &Cells| if own && k.0.is_empty() { area(&(sheet.to_string(), k.1)) } else { area(k) };
    let held = |v: &mut dyn Iterator<Item = (usize, String)>, n: usize| format!("<c:ptCount val=\"{n}\"/>{}", v.map(|(i, v)| format!("<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", xml_escape(&v))).collect::<String>());
    let sers = |kind: &str| {
        let mut out = String::new();
        for (i, s) in l.lines.iter().enumerate().filter(|s| s.1.kind == kind) {
            let kept = c.drawn.series.get(i);
            out.push_str(&format!("<c:ser><c:idx val=\"{i}\"/><c:order val=\"{i}\"/>"));
            match (&s.name, kept) {
                (Some(n), _) => out.push_str(&format!("<c:tx><c:strRef><c:f>{}</c:f></c:strRef></c:tx>", area(n))),
                (None, Some(k)) if !k.0.is_empty() => out.push_str(&format!("<c:tx><c:v>{}</c:v></c:tx>", xml_escape(&k.0))),
                _ => {}
            }
            if let Some(k) = &s.color {
                out.push_str(&if kind == "line" { format!("<c:spPr><a:ln w=\"28575\">{}</a:ln></c:spPr>", fill(k)) } else { format!("<c:spPr>{}</c:spPr>", fill(k)) });
            }
            if kind == "line" {
                let look = s.color.as_ref().map_or(String::new(), |k| format!("<c:spPr>{}</c:spPr>", fill(k)));
                out.push_str(&format!("<c:marker><c:symbol val=\"circle\"/>{look}</c:marker>"));
            }
            for (n, k) in s.points.iter().filter(|_| kind != "line" && kind != "area") {
                out.push_str(&format!("<c:dPt><c:idx val=\"{n}\"/><c:spPr>{}</c:spPr></c:dPt>", fill(k)));
            }
            if let Some(p) = &s.places {
                out.push_str(&format!("<c:cat><c:strRef><c:f>{}</c:f></c:strRef></c:cat>", area(p)));
            } else if !c.drawn.names.is_empty() && s.numbers.is_none() {
                out.push_str(&format!("<c:cat><c:strLit>{}</c:strLit></c:cat>", held(&mut c.drawn.names.iter().cloned().enumerate(), c.drawn.names.len())));
            }
            if let Some(v) = &s.numbers {
                out.push_str(&format!("<c:val><c:numRef><c:f>{}</c:f></c:numRef></c:val>", area(v)));
            } else if let Some(k) = kept {
                out.push_str(&format!("<c:val><c:numLit>{}</c:numLit></c:val>", held(&mut k.1.iter().enumerate().filter_map(|(i, v)| Some((i, v.as_ref()?.to_string()))), k.1.len())));
            }
            if kind == "line" {
                out.push_str("<c:smooth val=\"0\"/>");
            }
            out.push_str("</c:ser>");
        }
        out
    };
    let axes = "<c:axId val=\"500000001\"/><c:axId val=\"500000002\"/>";
    let how = |plain: &str| if l.shares { "percentStacked".to_string() } else if l.stacked { "stacked".into() } else { plain.into() };
    let mut kinds: Vec<&str> = l.lines.iter().map(|s| s.kind.as_str()).collect();
    if kinds.is_empty() {
        kinds.push(&c.kind);
    }
    let mut done: Vec<&str> = Vec::new();
    let mut out = String::new();
    for k in kinds {
        if done.contains(&k) {
            continue;
        }
        done.push(k);
        let s = sers(k);
        out.push_str(&match k {
            "pie" if l.hole => format!("<c:doughnutChart><c:varyColors val=\"1\"/>{s}<c:firstSliceAng val=\"0\"/><c:holeSize val=\"50\"/></c:doughnutChart>"),
            "pie" => format!("<c:pieChart><c:varyColors val=\"1\"/>{s}<c:firstSliceAng val=\"0\"/></c:pieChart>"),
            "line" => format!("<c:lineChart><c:grouping val=\"{}\"/><c:varyColors val=\"0\"/>{s}<c:marker val=\"1\"/>{axes}</c:lineChart>", if done.len() > 1 { "standard".into() } else { how("standard") }),
            "area" => format!("<c:areaChart><c:grouping val=\"{}\"/><c:varyColors val=\"0\"/>{s}{axes}</c:areaChart>", how("standard")),
            k => format!("<c:barChart><c:barDir val=\"{}\"/><c:grouping val=\"{}\"/><c:varyColors val=\"0\"/>{s}<c:gapWidth val=\"150\"/>{}{axes}</c:barChart>", if k == "bar" { "bar" } else { "col" }, how("clustered"), if l.stacked || l.shares { "<c:overlap val=\"100\"/>" } else { "" }),
        });
    }
    out
}

// ---------- .ods ----------

/// `Sheet.A1:Sheet.B9` as cells, whatever sheet that is.
fn there(v: &str) -> Option<Cells> {
    let (on, range) = crate::ods_chart::plain_range(v)?;
    if on == "local-table" || on == crate::workbook::NOWHERE {
        return None;
    }
    Some((on, parse_range(&range, MAX_ROWS)?))
}

pub fn read_ods(xml: &str) -> Look {
    let mut out = Look::default();
    let Ok(doc) = roxmltree::Document::parse(xml) else { return out };
    let named = |n: &Node, w: &str| n.tag_name().name() == w;
    let says = |n: &Node, k: &str| n.attributes().find(|a| a.name() == k).map(|a| a.value().to_string());
    let find = |w: &str| doc.descendants().find(|n| named(n, w));
    let (Some(chart), Some(plot)) = (find("chart"), find("plot-area")) else { return out };
    // `office:chart` holds the chart itself.
    let chart = chart.children().find(|c| named(c, "chart")).unwrap_or(chart);
    out.legend = chart.children().any(|c| named(&c, "legend"));
    let styles: BTreeMap<String, Node> = doc.descendants().filter(|n| named(n, "style")).filter_map(|n| Some((says(&n, "name")?, n))).collect();
    let look = |n: &Node, k: &str| styles.get(&says(n, "style-name")?)?.children().find_map(|p| says(&p, k));
    out.shares = look(&plot, "percentage").as_deref() == Some("true");
    out.stacked = out.shares || look(&plot, "stacked").as_deref() == Some("true");
    let across = look(&plot, "vertical").as_deref() == Some("true");
    let main = says(&chart, "class").unwrap_or_default();
    out.hole = main.ends_with("ring");
    let kind = |class: &str| match class.rsplit(':').next().unwrap_or_default() {
        "line" => "line",
        "area" => "area",
        "circle" | "ring" => "pie",
        _ if across => "bar",
        _ => "column",
    };
    let color = |n: &Node, line: bool| {
        let one = |k: &str| look(n, k).filter(|c| c.len() == 7 && c.starts_with('#')).map(|c| c.to_lowercase());
        if line { one("stroke-color").or_else(|| one("fill-color")) } else { one("fill-color").or_else(|| one("stroke-color")) }
    };
    let places = plot.descendants().find(|n| named(n, "categories")).and_then(|n| says(&n, "cell-range-address")).and_then(|a| there(&a));
    for s in plot.children().filter(|n| named(n, "series")).take(LINES_MAX) {
        let kind = kind(says(&s, "class").as_deref().unwrap_or(&main));
        let mut points = BTreeMap::new();
        let mut at = 0u32;
        for p in s.children().filter(|n| named(n, "data-point")) {
            let n = says(&p, "repeated").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1).max(1);
            if let Some(c) = color(&p, false) {
                points.extend((at..at.saturating_add(n).min(POINTS_MAX as u32)).map(|i| (i, c.clone())));
            }
            at = at.saturating_add(n);
        }
        let cells = |k: &str| says(&s, k).and_then(|a| there(&a));
        out.lines.push(Line { kind: kind.into(), name: cells("label-cell-address"), places: places.clone(), numbers: cells("values-cell-range-address"), color: color(&s, kind == "line"), points });
    }
    out
}

/// What of a chart's document says how it is drawn.
#[derive(Default)]
pub struct Made {
    pub styles: String,
    pub places: String,
    pub lines: String,
    /// The table of numbers that are the chart's own.
    pub table: String,
}

pub fn write_ods(sheet: &str, c: &Chart, l: &Look) -> Made {
    let mut out = Made::default();
    // The program reads a chart's numbers either all from cells or all from its own table.
    // Of a pie only the first shows.
    let shown = if c.kind == "pie" { 1 } else { l.lines.len() };
    let local = l.lines.iter().take(shown).any(|s| s.numbers.is_none()) && !c.drawn.series.is_empty();
    let on = |k: &Cells| if !k.0.is_empty() { k.0.clone() } else if c.look().is_some() { sheet.to_string() } else { c.on(sheet).to_string() };
    let range = |k: &Cells| {
        let (a, b) = k.1;
        xml_escape(&if a == b { address(&on(k), a) } else { format!("{}:{}", address(&on(k), a), ref_name(b)) })
    };
    let class = |k: &str| match k {
        "line" => "chart:line",
        "area" => "chart:area",
        "pie" if l.hole => "chart:ring",
        "pie" => "chart:circle",
        _ => "chart:bar",
    };
    let style = |name: &str, color: &str, line: bool| {
        format!("<style:style style:name=\"{name}\" style:family=\"chart\"><style:graphic-properties {}/></style:style>", if line { format!("draw:stroke=\"solid\" svg:stroke-width=\"0.08cm\" svg:stroke-color=\"{color}\"") } else { format!("draw:fill=\"solid\" draw:fill-color=\"{color}\"") })
    };
    let count = c.drawn.series.iter().map(|s| s.1.len()).max().unwrap_or(0).max(1);
    let own = |i: usize, a: usize, b: usize| {
        let col = crate::engine::col_name(i as u32 + 1);
        if a == b { format!("local-table.${col}${a}") } else { format!("local-table.${col}${a}:.${col}${b}") }
    };
    if local {
        out.places = format!("<chart:categories table:cell-range-address=\"local-table.$A$2:.$A${}\"/>", count + 1);
    } else if let Some(p) = l.lines.iter().find_map(|s| s.places.as_ref()) {
        out.places = format!("<chart:categories table:cell-range-address=\"{}\"/>", range(p));
    }
    for (i, s) in l.lines.iter().enumerate() {
        let mut more = String::new();
        if local {
            more = format!(" chart:values-cell-range-address=\"{}\" chart:label-cell-address=\"{}\"", own(i, 2, count + 1), own(i, 1, 1));
        } else {
            for (k, v) in [("values-cell-range-address", &s.numbers), ("label-cell-address", &s.name)] {
                if let Some(v) = v {
                    more.push_str(&format!(" chart:{k}=\"{}\"", range(v)));
                }
            }
        }
        if let Some(k) = &s.color {
            out.styles.push_str(&style(&format!("line{i}"), k, s.kind == "line"));
            more.push_str(&format!(" chart:style-name=\"line{i}\""));
        }
        let mut points = String::new();
        let mut at = 0;
        for (n, k) in s.points.iter().filter(|_| matches!(s.kind.as_str(), "pie" | "bar" | "column")) {
            if *n > at {
                points.push_str(&format!("<chart:data-point chart:repeated=\"{}\"/>", n - at));
            }
            out.styles.push_str(&style(&format!("point{i}_{n}"), k, false));
            points.push_str(&format!("<chart:data-point chart:style-name=\"point{i}_{n}\"/>"));
            at = n + 1;
        }
        out.lines.push_str(&format!("<chart:series{more} chart:class=\"{}\"", class(&s.kind)));
        out.lines.push_str(&if points.is_empty() { "/>".into() } else { format!(">{points}</chart:series>") });
    }
    if local {
        let word = |t: &str| format!("<table:table-cell office:value-type=\"string\"><text:p>{}</text:p></table:table-cell>", xml_escape(t));
        let head: String = c.drawn.series.iter().map(|s| word(&s.0)).collect();
        let mut rows = String::new();
        for r in 0..count {
            rows.push_str(&format!("<table:table-row>{}", word(c.drawn.names.get(r).map_or("", String::as_str))));
            for s in &c.drawn.series {
                rows.push_str(&s.1.get(r).copied().flatten().map_or("<table:table-cell/>".into(), |v| format!("<table:table-cell office:value-type=\"float\" office:value=\"{v}\"><text:p>{v}</text:p></table:table-cell>")));
            }
            rows.push_str("</table:table-row>");
        }
        out.table = format!("<table:table table:name=\"local-table\"><table:table-header-columns><table:table-column/></table:table-header-columns><table:table-columns><table:table-column table:number-columns-repeated=\"{}\"/></table:table-columns><table:table-header-rows><table:table-row><table:table-cell/>{head}</table:table-row></table:table-header-rows><table:table-rows>{rows}</table:table-rows></table:table>", c.drawn.series.len());
    }
    out
}

/// The cells of `c` one after the other: how many there are, and the nth. Of names on
/// several levels, the ones next to the drawing.
pub fn along(c: (Pos, Pos), names: bool) -> Vec<Pos> {
    let (a, b) = c;
    let down = b.row - a.row >= b.col - a.col;
    match (names, down) {
        (true, true) => (a.row..=b.row).take(POINTS_MAX).map(|row| Pos { row, col: b.col }).collect(),
        (true, false) => (a.col..=b.col).take(POINTS_MAX).map(|col| Pos { row: b.row, col }).collect(),
        _ => (a.row..=b.row).flat_map(|row| (a.col..=b.col).map(move |col| Pos { row, col })).take(POINTS_MAX).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbook::{Sheet, NOWHERE};

    fn pos(s: &str) -> Pos {
        crate::engine::parse_ref(s).expect("a cell")
    }

    fn at(on: &str, a: &str, b: &str) -> Option<Cells> {
        Some((on.into(), (pos(a), pos(b))))
    }

    fn mixed() -> Workbook {
        let mut s = Sheet::named("Data");
        for (k, v) in [("A1", "Fruit"), ("A2", "apple"), ("A3", "pear"), ("B1", "Kg"), ("B2", "5"), ("B3", "7"), ("D1", "Price"), ("D2", "2.5"), ("D3", "3")] {
            s.cells.insert(k.into(), v.into());
        }
        let line = |kind: &str, col: &str, color: &str| Line { kind: kind.into(), name: at("", &format!("{col}1"), &format!("{col}1")), places: at("", "A2", "A3"), numbers: at("", &format!("{col}2"), &format!("{col}3")), color: Some(color.into()), ..Line::default() };
        // Two columns apart, one of them a line; what is between them is not in it.
        let mut c = Chart { id: "a".into(), range: "A1:D3".into(), anchor: "F2".into(), ..Chart::default() };
        c.set_look(Look { lines: vec![line("column", "B", "#336699"), line("line", "D", "#cc3300")], legend: false, ..Look::default() });
        let mut p = Chart { id: "b".into(), kind: "pie".into(), range: "A1:B3".into(), anchor: "F20".into(), ..Chart::default() };
        p.set_look(Look { lines: vec![Line { points: [(1, "#00aa55".to_string())].into(), color: None, ..line("pie", "B", "") }], hole: true, ..Look::default() });
        let mut t = Chart { id: "c".into(), range: "A1:D3".into(), anchor: "F40".into(), ..Chart::default() };
        t.set_look(Look { lines: vec![line("column", "B", "#336699"), line("column", "D", "#cc3300")], stacked: true, shares: true, ..Look::default() });
        // The numbers of another file.
        let mut o = Chart { id: "d".into(), kind: "line".into(), source: NOWHERE.into(), anchor: "F60".into(), ..Chart::default() };
        o.drawn.names = vec!["x".into(), "y & z".into()];
        o.drawn.series = vec![("One".into(), vec![Some(1.5), None]), ("Two".into(), vec![Some(-3.0), Some(4.0)])];
        o.set_look(Look { lines: vec![Line { kind: "line".into(), ..Line::default() }; 2], ..Look::default() });
        s.charts = vec![c, p, t, o];
        Workbook { sheets: vec![s, Sheet::named("Other")], ..Workbook::default() }
    }

    fn same(a: &Workbook, b: &Workbook) {
        assert_eq!(a.sheets[0].charts.len(), b.sheets[0].charts.len());
        for (x, y) in a.sheets[0].charts.iter().zip(&b.sheets[0].charts) {
            assert_eq!((&x.kind, &x.anchor), (&y.kind, &y.anchor));
            assert_eq!(x.look().unwrap().told(y.look().unwrap()), None);
            if x.source == NOWHERE {
                assert_eq!((&x.drawn.names, &x.drawn.series), (&y.drawn.names, &y.drawn.series));
            }
        }
    }

    #[test]
    fn a_chart_keeps_its_lines_in_an_xlsx() {
        let wb = mixed();
        let back = crate::xlsx::import(&crate::xlsx::export(&wb).unwrap()).unwrap();
        same(&wb, &back);
    }

    #[test]
    fn a_chart_keeps_its_lines_in_an_ods() {
        let wb = mixed();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(crate::ods_io::export(&wb).unwrap())).unwrap();
        let mut parts = BTreeMap::new();
        for i in 0..z.len() {
            let mut f = z.by_index(i).unwrap();
            let mut d = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut d).unwrap();
            parts.insert(f.name().to_string(), d);
        }
        crate::ods_chart::write(&mut parts, &wb);
        let mut back = wb.clone();
        back.sheets[0].charts.clear();
        assert_eq!(crate::ods_chart::read(&parts, &mut back), 0);
        same(&wb, &back);
    }

    #[test]
    fn a_look_holds_until_the_chart_is_another() {
        let mut wb = mixed();
        let first = wb.sheets[0].charts[0].clone();
        wb.sheets[1].charts.push(first);
        let c = &mut wb.sheets[1].charts[0];
        c.source = "Data".into();
        let mut l = c.drawn.look.as_deref().unwrap().clone();
        l.lines.iter_mut().for_each(|l| l.numbers.as_mut().unwrap().0 = "Data".into());
        c.set_look(l);
        wb.rename_sheet(0, "Fruit").unwrap();
        let c = &wb.sheets[1].charts[0];
        assert_eq!((c.source.as_str(), c.look().unwrap().lines[1].numbers.clone()), ("Fruit", at("Fruit", "D2", "D3")));
        wb.delete_sheet(0).unwrap();
        let c = &mut wb.sheets[0].charts[0];
        assert_eq!((c.range.as_str(), c.look().unwrap().lines[1].numbers.clone()), ("", None));
        c.kind = "pie".into();
        assert!(c.look().is_none());
    }

    #[test]
    fn cells_one_after_the_other() {
        let names = |a: &str, b: &str, n| along((pos(a), pos(b)), n).iter().map(|p| ref_name(*p)).collect::<Vec<_>>();
        assert_eq!(names("A1", "B3", true), ["B1", "B2", "B3"]);
        assert_eq!(names("B2", "D2", false), ["B2", "C2", "D2"]);
        assert_eq!(names("B2", "D3", true), ["B3", "C3", "D3"]);
    }
}
