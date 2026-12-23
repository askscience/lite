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

pub const LINES_MAX: usize = 255;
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
    /// It goes by the second axis of numbers.
    pub second: bool,
    /// No numbers stand by it, where others have some ([`Look::says`]).
    pub mute: bool,
    /// The points of a scatter chart have a line through them.
    pub joined: bool,
}

/// An axis of numbers: its title, and where it begins and ends when that is set.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Axis {
    pub title: String,
    pub ends: (Option<f64>, Option<f64>),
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
    /// The side the legend is at when it is not the usual one: `t`, `b`, `l` or `r`.
    pub corner: String,
    /// The title of the axis of the names.
    pub across: String,
    pub up: [Axis; 2],
    /// Where the axis along a scatter chart begins and ends, when that is set.
    pub along: (Option<f64>, Option<f64>),
    /// The names run against their axis: from the right, or on bars from the top down.
    pub reversed: bool,
    /// What stands by the bars, points and slices: `value`, `percent` or nothing.
    pub says: String,
    /// Lines that name their cells by something else than their address, until the names of
    /// the file are known: which line, which of its three, and what it says.
    asks: Vec<(usize, u8, String)>,
}

impl Default for Look {
    fn default() -> Look {
        Look { of: Asked::default(), lines: Vec::new(), stacked: false, shares: false, hole: false, legend: true, corner: String::new(), across: String::new(), up: Default::default(), along: (None, None), reversed: false, says: String::new(), asks: Vec::new() }
    }
}

impl Look {
    /// What of a chart read again from the other format is not as it was.
    pub fn told(&self, o: &Look) -> Option<String> {
        let mut a = self.clone();
        a.of = o.of.clone();
        // One of the formats has the names of the places once.
        let mut o = o.clone();
        for l in [&mut a, &mut o] {
            let all = l.lines.iter().find_map(|l| l.places.clone());
            l.lines.iter_mut().for_each(|l| l.places.clone_from(&all));
        }
        // Without a side of its own the legend goes to the usual one.
        if a.corner.is_empty() || !a.legend {
            a.corner = o.corner.clone();
        }
        (a != o).then(|| format!("{a:?} now {o:?}"))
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
        // Another kind or other cells: its axes and the rest around the lines stay.
        let round = self.kind == "pie";
        // Bars run from the top down, as they are read, unless a file has them otherwise.
        let mut out = self.drawn.look.as_deref().map_or(Look { reversed: self.kind == "bar", ..Look::default() }, |l| Look {
            lines: Vec::new(),
            reversed: if (l.of.0 == "bar") == (self.kind == "bar") { l.reversed } else { self.kind == "bar" },
            along: if self.kind == "scatter" { l.along } else { (None, None) },
            asks: Vec::new(),
            up: [l.up[0].clone(), Axis::default()],
            says: if l.says == "percent" && !round { String::new() } else { l.says.clone() },
            ..l.clone()
        });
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
pub(crate) fn cells(f: &str, own: &str) -> Option<Cells> {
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

/// The kind of a group of lines of a plot area, the nearest one for the rare ones.
pub fn kind_of(group: &Node) -> Option<&'static str> {
    Some(match group.tag_name().name() {
        "barChart" | "bar3DChart" if child(group, NS_C, "barDir").and_then(|d| attr(&d, "val")) == Some("bar") => "bar",
        "barChart" | "bar3DChart" => "column",
        "lineChart" | "line3DChart" => "line",
        "areaChart" | "area3DChart" | "surfaceChart" | "surface3DChart" => "area",
        "stockChart" => "line",
        "scatterChart" | "bubbleChart" => "scatter",
        "radarChart" => "radar",
        "pieChart" | "pie3DChart" | "doughnutChart" | "ofPieChart" => "pie",
        _ => return None,
    })
}

/// Points and webs do not stand in one drawing with the other kinds.
fn settled(main: &'static str, kind: &'static str) -> &'static str {
    match (main, kind) {
        ("scatter" | "radar", _) => main,
        (_, "scatter" | "radar") => "line",
        _ => kind,
    }
}

/// The letters of a title.
fn said(n: &Node) -> String {
    n.descendants().filter(|n| n.has_tag_name((NS_A, "t"))).filter_map(|n| n.text()).collect()
}

/// The title of a chart itself, not of its axes.
pub fn title_xlsx(chart: &Node) -> String {
    child(chart, NS_C, "title").map(|t| said(&t)).unwrap_or_default()
}

/// The lines of a plot area as the file has them, each with its element.
pub fn read_xlsx<'a, 'i>(chart: &Node<'a, 'i>, own: &str, theme: &Theme) -> (Look, Vec<Node<'a, 'i>>) {
    let mut out = Look { legend: child(chart, NS_C, "legend").is_some(), ..Look::default() };
    let mut from = Vec::new();
    let val = |n: &Node, k: &str| child(n, NS_C, k).and_then(|d| attr(&d, "val")).map(str::to_string);
    out.corner = child(chart, NS_C, "legend").and_then(|l| val(&l, "legendPos")).filter(|p| matches!(p.as_str(), "t" | "b" | "l" | "r")).unwrap_or_default();
    let Some(plot) = child(chart, NS_C, "plotArea") else { return (out, from) };
    let axes: Vec<Node> = plot.children().filter(|n| matches!(n.tag_name().name(), "catAx" | "dateAx" | "valAx" | "serAx")).collect();
    // The axes a group goes by: that of the names, and that of the numbers.
    let of = |g: &Node, numbers: bool| {
        let mut by = g.children().filter(|n| n.has_tag_name((NS_C, "axId"))).filter_map(|n| attr(&n, "val")).filter_map(|id| axes.iter().position(|a| a.tag_name().name() != "serAx" && val(a, "axId").as_deref() == Some(id))).collect::<Vec<_>>();
        // Of the two axes of numbers a scatter chart has the last is the one upwards.
        let up = by.iter().rposition(|a| axes[*a].tag_name().name() == "valAx").map(|i| by.remove(i));
        if numbers { up } else { by.first().copied() }
    };
    let first = plot.children().find(|g| kind_of(g).is_some());
    let main = first.and_then(|g| of(&g, true));
    let axis = |a: usize| {
        let end = |k: &str| child(&axes[a], NS_C, "scaling").and_then(|s| val(&s, k)).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite());
        Axis { title: child(&axes[a], NS_C, "title").map(|t| said(&t)).unwrap_or_default(), ends: (end("min"), end("max")) }
    };
    if let Some(a) = first.and_then(|g| of(&g, false)) {
        let scatter = axes[a].tag_name().name() == "valAx";
        let Axis { title, ends } = axis(a);
        out.across = title;
        out.along = if scatter { ends } else { (None, None) };
        out.reversed = !scatter && child(&axes[a], NS_C, "scaling").and_then(|s| val(&s, "orientation")).as_deref() == Some("maxMin");
    }
    out.up[0] = main.map(axis).unwrap_or_default();
    let first = first.and_then(|g| kind_of(&g)).unwrap_or_default();
    for (g, kind) in plot.children().filter_map(|g| Some((g, settled(first, kind_of(&g)?)))) {
        let how = child(&g, NS_C, "grouping").and_then(|d| attr(&d, "val"));
        out.stacked |= matches!(how, Some("stacked" | "percentStacked"));
        out.shares |= how == Some("percentStacked");
        out.hole |= g.tag_name().name() == "doughnutChart";
        let by = of(&g, true);
        let second = by.is_some() && by != main && matches!(kind, "column" | "line" | "area");
        if let Some(a) = by.filter(|_| second) {
            out.up[1] = axis(a);
        }
        let says = |n: &Node| {
            let l = child(n, NS_C, "dLbls")?;
            let on = |k: &str| matches!(val(&l, k).as_deref(), Some("1" | "true"));
            if on("showPercent") { Some("percent") } else { on("showVal").then_some("value") }
        };
        let style = child(&g, NS_C, "scatterStyle").and_then(|d| attr(&d, "val"));
        let (xs, ys) = if g.children().any(|s| child(&s, NS_C, "yVal").is_some()) { ("xVal", "yVal") } else { ("cat", "val") };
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
            let (name, places, numbers) = (at(0, "tx"), at(1, xs), at(2, ys));
            let points = s.children().filter(|n| n.has_tag_name((NS_C, "dPt"))).filter_map(|p| Some((child(&p, NS_C, "idx").and_then(|i| attr(&i, "val"))?.parse().ok()?, shown(&p, false, theme)?))).take(POINTS_MAX).collect();
            // What a line says of its own numbers goes before what its group does.
            let told = if child(&s, NS_C, "dLbls").is_some() { says(&s) } else { says(&g) };
            if let (true, Some(w)) = (out.says.is_empty(), told) {
                out.says = w.into();
            }
            let stroke = child(&s, NS_C, "spPr").and_then(|p| child(&p, NS_A, "ln"));
            let joined = kind == "scatter" && g.tag_name().name() == "scatterChart" && !matches!(style, Some("marker" | "none")) && !stroke.is_some_and(|l| child(&l, NS_A, "noFill").is_some());
            let mark = || child(&s, NS_C, "marker").and_then(|m| shown(&m, false, theme));
            let color = shown(&s, matches!(kind, "line" | "radar" | "scatter"), theme).or_else(|| mark().filter(|_| matches!(kind, "line" | "radar" | "scatter")));
            out.lines.push(Line { kind: kind.into(), name, places, numbers, color, points, second, mute: told.is_none(), joined });
            from.push(s);
        }
    }
    out.lines.iter_mut().for_each(|l| l.mute &= !out.says.is_empty());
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
    let sers = |kind: &str, second: bool| {
        let mut out = String::new();
        for (i, s) in l.lines.iter().enumerate().filter(|s| s.1.kind == kind && s.1.second == second) {
            let kept = c.drawn.series.get(i);
            out.push_str(&format!("<c:ser><c:idx val=\"{i}\"/><c:order val=\"{i}\"/>"));
            match (&s.name, kept) {
                (Some(n), _) => out.push_str(&format!("<c:tx><c:strRef><c:f>{}</c:f></c:strRef></c:tx>", area(n))),
                (None, Some(k)) if !k.0.is_empty() => out.push_str(&format!("<c:tx><c:v>{}</c:v></c:tx>", xml_escape(&k.0))),
                _ => {}
            }
            if let Some(k) = &s.color {
                out.push_str(&if matches!(kind, "line" | "radar") || (kind == "scatter" && s.joined) { format!("<c:spPr><a:ln w=\"28575\">{}</a:ln></c:spPr>", fill(k)) } else if kind == "scatter" { String::new() } else { format!("<c:spPr>{}</c:spPr>", fill(k)) });
            }
            if kind == "scatter" && !s.joined {
                out.push_str("<c:spPr><a:ln w=\"19050\"><a:noFill/></a:ln></c:spPr>");
            }
            if matches!(kind, "line" | "radar" | "scatter") {
                let look = s.color.as_ref().map_or(String::new(), |k| format!("<c:spPr>{}</c:spPr>", fill(k)));
                out.push_str(&format!("<c:marker><c:symbol val=\"circle\"/>{look}</c:marker>"));
            }
            for (n, k) in s.points.iter().filter(|_| matches!(kind, "pie" | "bar" | "column")) {
                out.push_str(&format!("<c:dPt><c:idx val=\"{n}\"/><c:spPr>{}</c:spPr></c:dPt>", fill(k)));
            }
            if !l.says.is_empty() && !s.mute {
                let on = |k: &str| u8::from(l.says == k);
                out.push_str(&format!("<c:dLbls><c:showLegendKey val=\"0\"/><c:showVal val=\"{}\"/><c:showCatName val=\"0\"/><c:showSerName val=\"0\"/><c:showPercent val=\"{}\"/><c:showBubbleSize val=\"0\"/></c:dLbls>", on("value"), on("percent")));
            }
            let (xs, ys) = if kind == "scatter" { ("xVal", "yVal") } else { ("cat", "val") };
            let number = |t: &String| t.trim().parse::<f64>().ok().filter(|v| v.is_finite());
            if let Some(p) = &s.places {
                let list = if kind == "scatter" { "numRef" } else { "strRef" };
                out.push_str(&format!("<c:{xs}><c:{list}><c:f>{}</c:f></c:{list}></c:{xs}>", area(p)));
            } else if !c.drawn.names.is_empty() && s.numbers.is_none() && (kind != "scatter" || c.drawn.names.iter().any(|n| number(n).is_some())) {
                let list = if kind == "scatter" { "numLit" } else { "strLit" };
                out.push_str(&format!("<c:{xs}><c:{list}>{}</c:{list}></c:{xs}>", held(&mut c.drawn.names.iter().enumerate().filter_map(|(i, n)| if kind == "scatter" { Some((i, number(n)?.to_string())) } else { Some((i, n.clone())) }), c.drawn.names.len())));
            }
            if let Some(v) = &s.numbers {
                out.push_str(&format!("<c:{ys}><c:numRef><c:f>{}</c:f></c:numRef></c:{ys}>", area(v)));
            } else if let Some(k) = kept {
                out.push_str(&format!("<c:{ys}><c:numLit>{}</c:numLit></c:{ys}>", held(&mut k.1.iter().enumerate().filter_map(|(i, v)| Some((i, v.as_ref()?.to_string()))), k.1.len())));
            }
            if kind == "line" {
                out.push_str("<c:smooth val=\"0\"/>");
            }
            out.push_str("</c:ser>");
        }
        out
    };
    let how = |plain: &str| if l.shares { "percentStacked".to_string() } else if l.stacked { "stacked".into() } else { plain.into() };
    let mut kinds: Vec<(&str, bool)> = l.lines.iter().map(|s| (s.kind.as_str(), s.second)).collect();
    if kinds.is_empty() {
        kinds.push((&c.kind, false));
    }
    let mut done: Vec<(&str, bool)> = Vec::new();
    let mut out = String::new();
    for k in kinds {
        if done.contains(&k) {
            continue;
        }
        done.push(k);
        let s = sers(k.0, k.1);
        let axes = if k.1 { "<c:axId val=\"500000003\"/><c:axId val=\"500000004\"/>" } else { "<c:axId val=\"500000001\"/><c:axId val=\"500000002\"/>" };
        out.push_str(&match k.0 {
            "pie" if l.hole => format!("<c:doughnutChart><c:varyColors val=\"1\"/>{s}<c:firstSliceAng val=\"0\"/><c:holeSize val=\"50\"/></c:doughnutChart>"),
            "pie" => format!("<c:pieChart><c:varyColors val=\"1\"/>{s}<c:firstSliceAng val=\"0\"/></c:pieChart>"),
            "line" => format!("<c:lineChart><c:grouping val=\"{}\"/><c:varyColors val=\"0\"/>{s}<c:marker val=\"1\"/>{axes}</c:lineChart>", if done.len() > 1 { "standard".into() } else { how("standard") }),
            "area" => format!("<c:areaChart><c:grouping val=\"{}\"/><c:varyColors val=\"0\"/>{s}{axes}</c:areaChart>", how("standard")),
            "radar" => format!("<c:radarChart><c:radarStyle val=\"marker\"/><c:varyColors val=\"0\"/>{s}{axes}</c:radarChart>"),
            "scatter" => format!("<c:scatterChart><c:scatterStyle val=\"lineMarker\"/><c:varyColors val=\"0\"/>{s}{axes}</c:scatterChart>"),
            k => format!("<c:barChart><c:barDir val=\"{}\"/><c:grouping val=\"{}\"/><c:varyColors val=\"0\"/>{s}<c:gapWidth val=\"150\"/>{}{axes}</c:barChart>", if k == "bar" { "bar" } else { "col" }, how("clustered"), if l.stacked || l.shares { "<c:overlap val=\"100\"/>" } else { "" }),
        });
    }
    out
}

/// The axes those groups go by.
pub fn axes_xlsx(c: &Chart, l: &Look) -> String {
    if c.kind == "pie" {
        return String::new();
    }
    let title = |t: &str| if t.is_empty() { String::new() } else { format!("<c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:t>{}</a:t></a:r></a:p></c:rich></c:tx><c:overlay val=\"0\"/></c:title>", xml_escape(t)) };
    let end = |k: &str, v: Option<f64>| v.map_or(String::new(), |v| format!("<c:{k} val=\"{v}\"/>"));
    let (low, side) = if c.kind == "bar" { ("l", "b") } else { ("b", "l") };
    let way = if l.reversed { "maxMin" } else { "minMax" };
    let names = |id: u32, cross: u32, gone: u8, t: &str| format!("<c:catAx><c:axId val=\"{id}\"/><c:scaling><c:orientation val=\"{way}\"/></c:scaling><c:delete val=\"{gone}\"/><c:axPos val=\"{low}\"/>{}<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:tickLblPos val=\"nextTo\"/><c:crossAx val=\"{cross}\"/><c:crosses val=\"autoZero\"/><c:auto val=\"1\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset val=\"100\"/></c:catAx>", title(t));
    let numbers = |id: u32, cross: u32, a: &Axis, more: bool| format!(
        "<c:valAx><c:axId val=\"{id}\"/><c:scaling><c:orientation val=\"minMax\"/>{}{}</c:scaling><c:delete val=\"0\"/><c:axPos val=\"{}\"/>{}{}<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:tickLblPos val=\"nextTo\"/><c:crossAx val=\"{cross}\"/><c:crosses val=\"{}\"/><c:crossBetween val=\"between\"/></c:valAx>",
        end("max", a.ends.1), end("min", a.ends.0), if more { "r" } else { side }, if more { "" } else { "<c:majorGridlines/>" }, title(&a.title), if more != l.reversed { "max" } else { "autoZero" }
    );
    let along = format!(
        "<c:valAx><c:axId val=\"500000001\"/><c:scaling><c:orientation val=\"minMax\"/>{}{}</c:scaling><c:delete val=\"0\"/><c:axPos val=\"b\"/>{}<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:tickLblPos val=\"nextTo\"/><c:crossAx val=\"500000002\"/><c:crosses val=\"autoZero\"/><c:crossBetween val=\"midCat\"/></c:valAx>",
        end("max", l.along.1), end("min", l.along.0), title(&l.across)
    );
    let mut out = if c.kind == "scatter" { along } else { names(500_000_001, 500_000_002, 0, &l.across) } + &numbers(500_000_002, 500_000_001, &l.up[0], false);
    if l.lines.iter().any(|s| s.second) {
        out += &(numbers(500_000_004, 500_000_003, &l.up[1], true) + &names(500_000_003, 500_000_004, 1, ""));
    }
    out
}

// ---------- .ods ----------

/// `Sheet.A1:Sheet.B9` as cells, whatever sheet that is.
pub(crate) fn there(v: &str) -> Option<Cells> {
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
    let legend = chart.children().find(|c| named(c, "legend"));
    out.legend = legend.is_some();
    out.corner = match legend.and_then(|l| says(&l, "legend-position")).as_deref() {
        Some("top") => "t",
        Some("bottom") => "b",
        Some("start") => "l",
        Some("end") => "r",
        _ => "",
    }
    .into();
    let styles: BTreeMap<String, Node> = doc.descendants().filter(|n| named(n, "style")).filter_map(|n| Some((says(&n, "name")?, n))).collect();
    let look = |n: &Node, k: &str| styles.get(&says(n, "style-name")?)?.children().find_map(|p| says(&p, k));
    out.shares = look(&plot, "percentage").as_deref() == Some("true");
    out.stacked = out.shares || look(&plot, "stacked").as_deref() == Some("true");
    let across = look(&plot, "vertical").as_deref() == Some("true");
    let main = says(&chart, "class").unwrap_or_default();
    for a in plot.children().filter(|n| named(n, "axis")) {
        let title = a.children().find(|c| named(c, "title")).map(|t| t.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect::<String>()).unwrap_or_default();
        let second = says(&a, "name").is_some_and(|n| n.starts_with("secondary"));
        match says(&a, "dimension").as_deref() {
            Some("x") if !second => {
                let end = |k: &str| look(&a, k).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite());
                out.along = if main.ends_with("scatter") || main.ends_with("bubble") { (end("minimum"), end("maximum")) } else { (None, None) };
                out.reversed = look(&a, "reverse-direction").as_deref() == Some("true");
                out.across = title;
            }
            Some("y") => {
                let end = |k: &str| look(&a, k).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite());
                out.up[usize::from(second)] = Axis { title, ends: (end("minimum"), end("maximum")) };
            }
            _ => {}
        }
    }
    let told = |n: &Node| match look(n, "data-label-number").as_deref() {
        Some("percentage" | "value-and-percentage") => Some("percent"),
        Some("value") => Some("value"),
        _ => None,
    };
    let all = told(&plot);
    out.hole = main.ends_with("ring");
    let kind = |class: &str| match class.rsplit(':').next().unwrap_or_default() {
        "line" | "stock" => "line",
        "area" | "surface" => "area",
        "circle" | "ring" => "pie",
        "scatter" | "bubble" => "scatter",
        "radar" | "filled-radar" => "radar",
        _ if across => "bar",
        _ => "column",
    };
    let color = |n: &Node, line: bool| {
        let one = |k: &str| look(n, k).filter(|c| c.len() == 7 && c.starts_with('#')).map(|c| c.to_lowercase());
        if line { one("stroke-color").or_else(|| one("fill-color")) } else { one("fill-color").or_else(|| one("stroke-color")) }
    };
    let places = plot.descendants().find(|n| named(n, "categories")).and_then(|n| says(&n, "cell-range-address")).and_then(|a| there(&a));
    let first = kind(&main);
    let mut along = None;
    for s in plot.children().filter(|n| named(n, "series")).take(LINES_MAX) {
        let kind = settled(first, kind(says(&s, "class").as_deref().unwrap_or(&main)));
        let mut points = BTreeMap::new();
        let mut at = 0u32;
        for p in s.children().filter(|n| named(n, "data-point")) {
            let n = says(&p, "repeated").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1).max(1);
            if let Some(c) = color(&p, false) {
                points.extend((at..at.saturating_add(n).min(POINTS_MAX as u32)).map(|i| (i, c.clone())));
            }
            at = at.saturating_add(n);
        }
        // What a line says of its own numbers goes before what all do.
        let told = if look(&s, "data-label-number").is_some() { told(&s) } else { all };
        if let (true, Some(w)) = (out.says.is_empty(), told) {
            out.says = w.into();
        }
        let second = says(&s, "attached-axis").is_some_and(|a| a.starts_with("secondary")) && matches!(kind, "column" | "line" | "area");
        let cells = |k: &str| says(&s, k).and_then(|a| there(&a));
        // The numbers along are named once for the lines that share them.
        if let Some(d) = s.children().find(|n| named(n, "domain")) {
            along = says(&d, "cell-range-address").and_then(|a| there(&a));
        }
        let scatter = kind == "scatter";
        let joined = scatter && main.ends_with("scatter") && look(&s, "stroke").as_deref() != Some("none");
        out.lines.push(Line { kind: kind.into(), name: cells("label-cell-address"), places: if scatter { along.clone() } else { places.clone() }, numbers: cells("values-cell-range-address"), color: color(&s, matches!(kind, "line" | "radar" | "scatter")), points, second, mute: told.is_none(), joined });
    }
    out.lines.iter_mut().for_each(|l| l.mute &= !out.says.is_empty());
    if !out.lines.iter().any(|l| l.second) {
        out.up[1] = Axis::default();
    }
    out
}

/// What of a chart's document says how it is drawn.
#[derive(Default)]
pub struct Made {
    pub styles: String,
    /// The axes, with the names of the places.
    pub axes: String,
    pub lines: String,
    /// The table of numbers that are the chart's own.
    pub table: String,
}

pub fn write_ods(sheet: &str, c: &Chart, l: &Look) -> Made {
    let mut out = Made::default();
    let mut places = String::new();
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
        "scatter" => "chart:scatter",
        "radar" => "chart:radar",
        _ => "chart:bar",
    };
    let says = match l.says.as_str() {
        "value" => " chart:data-label-number=\"value\"",
        "percent" => " chart:data-label-number=\"percentage\"",
        _ => "",
    };
    let style = |name: &str, color: Option<&str>, s: &Line| {
        let line = matches!(s.kind.as_str(), "line" | "radar") || s.joined;
        let (says, dots) = (if s.mute { "" } else { says }, s.kind == "scatter");
        let paint = color.map_or(String::new(), |color| format!("<style:graphic-properties {}/>", if line { format!("draw:stroke=\"solid\" svg:stroke-width=\"0.08cm\" svg:stroke-color=\"{color}\"") } else { format!("draw:fill=\"solid\" draw:fill-color=\"{color}\"") }));
        let paint = if dots && !line { format!("<style:graphic-properties draw:stroke=\"none\"{}/>", color.map_or(String::new(), |c| format!(" svg:stroke-color=\"{c}\" draw:fill-color=\"{c}\""))) } else { paint };
        let more = if dots { " chart:symbol-type=\"automatic\"" } else { "" };
        let says = if says.is_empty() && more.is_empty() { String::new() } else { format!("<style:chart-properties{more}{says}/>") };
        format!("<style:style style:name=\"{name}\" style:family=\"chart\">{says}{paint}</style:style>")
    };
    // The numbers along have a column of their own there.
    let scatter = c.kind == "scatter";
    let count = c.drawn.series.iter().map(|s| s.1.len()).max().unwrap_or(0).max(1);
    let own = |i: usize, a: usize, b: usize| {
        let col = crate::engine::col_name(i as u32 + 1 + u32::from(scatter));
        if a == b { format!("local-table.${col}${a}") } else { format!("local-table.${col}${a}:.${col}${b}") }
    };
    if scatter {
        // Every line names its own.
    } else if local {
        places = format!("<chart:categories table:cell-range-address=\"local-table.$A$2:.$A${}\"/>", count + 1);
    } else if let Some(p) = l.lines.iter().find_map(|s| s.places.as_ref()) {
        places = format!("<chart:categories table:cell-range-address=\"{}\"/>", range(p));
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
        if s.color.is_some() || s.kind == "scatter" || !(says.is_empty() || s.mute) {
            out.styles.push_str(&style(&format!("line{i}"), s.color.as_deref(), s));
            more.push_str(&format!(" chart:style-name=\"line{i}\""));
        }
        if s.second {
            more.push_str(" chart:attached-axis=\"secondary-y\"");
        }
        let along = if !scatter { None } else if local { Some(format!("local-table.$B$2:.$B${}", count + 1)) } else { s.places.as_ref().map(&range) };
        let mut points = along.map_or(String::new(), |a| format!("<chart:domain table:cell-range-address=\"{a}\"/>"));
        let mut at = 0;
        for (n, k) in s.points.iter().filter(|_| matches!(s.kind.as_str(), "pie" | "bar" | "column")) {
            if *n > at {
                points.push_str(&format!("<chart:data-point chart:repeated=\"{}\"/>", n - at));
            }
            out.styles.push_str(&style(&format!("point{i}_{n}"), Some(k), s));
            points.push_str(&format!("<chart:data-point chart:style-name=\"point{i}_{n}\"/>"));
            at = n + 1;
        }
        out.lines.push_str(&format!("<chart:series{more} chart:class=\"{}\"", class(&s.kind)));
        out.lines.push_str(&if points.is_empty() { "/>".into() } else { format!(">{points}</chart:series>") });
    }
    let title = |t: &str| if t.is_empty() { String::new() } else { format!("<chart:title><text:p>{}</text:p></chart:title>", xml_escape(t)) };
    out.axes = format!("<chart:axis chart:dimension=\"x\" chart:name=\"primary-x\" chart:style-name=\"along\">{}{places}</chart:axis>", title(&l.across));
    let end = |k: &str, v: Option<f64>| v.map_or(String::new(), |v| format!(" chart:{k}=\"{v}\""));
    out.styles.push_str(&format!("<style:style style:name=\"along\" style:family=\"chart\"><style:chart-properties chart:display-label=\"true\"{}{}{}/></style:style>", if l.reversed { " chart:reverse-direction=\"true\"" } else { "" }, end("minimum", l.along.0), end("maximum", l.along.1)));
    for (i, a) in l.up.iter().enumerate().take(1 + usize::from(l.lines.iter().any(|s| s.second))) {
        // Its place stays when the names run the other way.
        out.styles.push_str(&format!("<style:style style:name=\"up{i}\" style:family=\"chart\"><style:chart-properties chart:display-label=\"true\"{}{}{}/></style:style>", end("minimum", a.ends.0), end("maximum", a.ends.1), if l.reversed && i == 0 { " chart:axis-position=\"end\"" } else { "" }));
        out.axes.push_str(&format!("<chart:axis chart:dimension=\"y\" chart:name=\"{}-y\" chart:style-name=\"up{i}\">{}{}</chart:axis>", ["primary", "secondary"][i], title(&a.title), if i == 0 { "<chart:grid chart:class=\"major\"/>" } else { "" }));
    }
    if local {
        let word = |t: &str| format!("<table:table-cell office:value-type=\"string\"><text:p>{}</text:p></table:table-cell>", xml_escape(t));
        let head: String = scatter.then(|| word("")).into_iter().chain(c.drawn.series.iter().map(|s| word(&s.0))).collect();
        let number = |v: Option<f64>| v.map_or("<table:table-cell/>".into(), |v| format!("<table:table-cell office:value-type=\"float\" office:value=\"{v}\"><text:p>{v}</text:p></table:table-cell>"));
        let mut rows = String::new();
        for r in 0..count {
            let name = c.drawn.names.get(r).map_or("", String::as_str);
            rows.push_str(&format!("<table:table-row>{}", word(name)));
            if scatter {
                rows.push_str(&number(Some(name.trim().parse().ok().filter(|v: &f64| v.is_finite()).unwrap_or(r as f64 + 1.0))));
            }
            for s in &c.drawn.series {
                rows.push_str(&number(s.1.get(r).copied().flatten()));
            }
            rows.push_str("</table:table-row>");
        }
        out.table = format!("<table:table table:name=\"local-table\"><table:table-header-columns><table:table-column/></table:table-header-columns><table:table-columns><table:table-column table:number-columns-repeated=\"{}\"/></table:table-columns><table:table-header-rows><table:table-row><table:table-cell/>{head}</table:table-row></table:table-header-rows><table:table-rows>{rows}</table:table-rows></table:table>", c.drawn.series.len() + usize::from(scatter));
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
        c.set_look(Look { lines: vec![line("column", "B", "#336699"), Line { second: true, ..line("line", "D", "#cc3300") }], legend: false, across: "Kinds".into(), up: [Axis { title: "Kg & g".into(), ends: (Some(-1.0), None) }, Axis { title: "Price".into(), ends: (None, Some(9.5)) }], says: "value".into(), ..Look::default() });
        let mut p = Chart { id: "b".into(), kind: "pie".into(), range: "A1:B3".into(), anchor: "F20".into(), ..Chart::default() };
        p.set_look(Look { lines: vec![Line { points: [(1, "#00aa55".to_string())].into(), color: None, ..line("pie", "B", "") }], hole: true, says: "percent".into(), corner: "l".into(), ..Look::default() });
        let mut t = Chart { id: "c".into(), range: "A1:D3".into(), anchor: "F40".into(), ..Chart::default() };
        t.set_look(Look { lines: vec![line("column", "B", "#336699"), line("column", "D", "#cc3300")], stacked: true, shares: true, ..Look::default() });
        // The numbers of another file.
        let mut o = Chart { id: "d".into(), kind: "line".into(), source: NOWHERE.into(), anchor: "F60".into(), ..Chart::default() };
        o.drawn.names = vec!["x".into(), "y & z".into()];
        o.drawn.series = vec![("One".into(), vec![Some(1.5), None]), ("Two".into(), vec![Some(-3.0), Some(4.0)])];
        o.set_look(Look { lines: vec![Line { kind: "line".into(), ..Line::default() }; 2], ..Look::default() });
        // Points of two lines, the second along its own numbers; a web; bars from the top down.
        let mut d = Chart { id: "e".into(), kind: "scatter".into(), range: "B1:D3".into(), anchor: "F80".into(), ..Chart::default() };
        d.set_look(Look { lines: vec![Line { places: at("", "B2", "B3"), joined: true, mute: true, ..line("scatter", "D", "#cc3300") }, Line { places: at("", "D2", "D3"), ..line("scatter", "B", "#336699") }], across: "Along".into(), along: (Some(0.5), Some(12.0)), says: "value".into(), ..Look::default() });
        let mut e = Chart { id: "f".into(), kind: "radar".into(), range: "A1:B3".into(), anchor: "F100".into(), ..Chart::default() };
        e.set_look(Look { lines: vec![line("radar", "B", "#336699")], ..Look::default() });
        let mut f = Chart { id: "g".into(), kind: "bar".into(), range: "A1:B3".into(), anchor: "H2".into(), ..Chart::default() };
        f.set_look(Look { lines: vec![line("bar", "B", "#336699")], reversed: true, ..Look::default() });
        let mut g = Chart { id: "h".into(), kind: "scatter".into(), source: NOWHERE.into(), anchor: "H20".into(), ..Chart::default() };
        g.drawn.names = vec!["1.5".into(), "4".into()];
        g.drawn.series = o.drawn.series.clone();
        g.set_look(Look { lines: vec![Line { kind: "scatter".into(), ..Line::default() }; 2], ..Look::default() });
        s.charts = vec![c, p, t, o, d, e, f, g];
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
