//! The setup of a sheet in `.ods`: part of it is in the style of its table, part is around
//! its rows and columns, the paper is a page style and how it is looked at a setting.

use std::collections::{BTreeSet, HashMap};

use roxmltree::{Document, Node, NodeId};

use super::{is_blank, length, Band, Group, Guard, Letters, Paper, Piece, Setup, What};
use crate::ods_io::{range_address, read_faces, read_text_font, spaced, split_ref_part, NS_CONFIG, NS_FO, NS_STYLE, NS_TABLE, NS_TEXT};
use crate::workbook::{clean_color, xml_escape, CellFormat, Sheet};

const LEGACY: &str = "http://docs.oasis-open.org/office/ns/table/legacy-hash-excel";
const KEY: &str = "table:protection-key";
/// What may be done on a protected sheet: here, and in an .xlsx, where it says it may not.
const MAY: [(&str, &str); 8] = [
    ("select-protected-cells", "selectLockedCells"), ("select-unprotected-cells", "selectUnlockedCells"), ("insert-columns", "insertColumns"), ("insert-rows", "insertRows"),
    ("delete-columns", "deleteColumns"), ("delete-rows", "deleteRows"), ("use-autofilter", "autoFilter"), ("use-pivot", "pivotTables"),
];

fn style<'a>(n: &Node<'a, '_>, k: &str) -> Option<&'a str> {
    n.attribute((NS_STYLE, k))
}

fn inside<'a, 'i>(n: &Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.is_element() && c.tag_name().name() == name)
}

// ---------- reading ----------

/// How a sheet is looked at.
#[derive(Default, Clone)]
struct View {
    no_grid: Option<bool>,
    no_heads: Option<bool>,
    zoom: Option<u32>,
}

/// What a file says in its styles and settings.
#[derive(Default)]
pub struct Book<'a, 'i> {
    tables: HashMap<&'a str, Node<'a, 'i>>,
    masters: HashMap<&'a str, Node<'a, 'i>>,
    layouts: HashMap<&'a str, Node<'a, 'i>>,
    texts: HashMap<&'a str, Node<'a, 'i>>,
    faces: HashMap<String, String>,
    /// Styles of rows and columns that begin a page.
    breaks: BTreeSet<&'a str>,
    views: HashMap<String, View>,
    all: View,
}

impl<'a, 'i> Book<'a, 'i> {
    pub fn read(content: Node<'a, 'i>, styles: Option<Node<'a, 'i>>, settings: Option<&Document>) -> Book<'a, 'i> {
        let mut b = Book::default();
        for root in styles.into_iter().chain([content]) {
            read_faces(&root, &mut b.faces);
            for n in root.descendants().filter(|n| n.tag_name().namespace() == Some(NS_STYLE)) {
                let Some(name) = style(&n, "name") else { continue };
                match (n.tag_name().name(), style(&n, "family")) {
                    ("style", Some("table")) => drop(b.tables.insert(name, n)),
                    ("style", Some("text")) => drop(b.texts.insert(name, n)),
                    ("style", Some("table-row" | "table-column")) if n.children().any(|p| p.attribute((NS_FO, "break-before")) == Some("page")) => drop(b.breaks.insert(name)),
                    ("master-page", _) => drop(b.masters.insert(name, n)),
                    ("page-layout", _) => drop(b.layouts.insert(name, n)),
                    _ => {}
                }
            }
        }
        for e in settings.iter().flat_map(|d| d.descendants()).filter(|n| n.has_tag_name((NS_CONFIG, "config-item-map-entry"))) {
            let item = |name: &str| e.children().find(|c| c.attribute((NS_CONFIG, "name")) == Some(name)).and_then(|c| c.text());
            let off = |name: &str| item(name).map(|v| v.trim() == "false");
            let v = View { no_grid: off("ShowGrid"), no_heads: off("HasColumnRowHeaders"), zoom: item("ZoomValue").and_then(|v| v.trim().parse().ok()).filter(|z| (10..=400).contains(z)) };
            match e.attribute((NS_CONFIG, "name")) {
                Some(name) => drop(b.views.insert(name.into(), v)),
                None => b.all = v,
            }
        }
        b
    }

    /// Whether a page begins with a line of this style.
    pub fn breaks(&self, line: &Node) -> bool {
        line.attribute((NS_TABLE, "style-name")).is_some_and(|s| self.breaks.contains(s))
    }

    pub fn sheet(&self, table: &Node, name: &str) -> Setup {
        let mut out = Setup::default();
        let own = table.attribute((NS_TABLE, "style-name")).and_then(|s| self.tables.get(s));
        if let Some(p) = own.and_then(|s| inside(s, "table-properties")) {
            out.tab = p.attributes().find(|a| a.name() == "tab-color").and_then(|a| clean_color(a.value()));
            out.leftward = style(&p, "writing-mode") == Some("rl-tb");
        }
        let none = View::default();
        let v = self.views.get(name).unwrap_or(&none);
        out.no_grid = v.no_grid.or(self.all.no_grid).unwrap_or(false);
        out.no_heads = v.no_heads.or(self.all.no_heads).unwrap_or(false);
        out.zoom = v.zoom.or(self.all.zoom).filter(|z| *z != 100);
        out.guard = guard(table, "protected");
        out.areas = areas(table.attribute((NS_TABLE, "print-ranges")).unwrap_or(""));
        let master = own.and_then(|s| style(s, "master-page-name")).filter(|m| !m.is_empty()).unwrap_or("Default");
        out.paper = self.masters.get(master).and_then(|m| self.paper(m));
        out
    }

    fn paper(&self, master: &Node) -> Option<Paper> {
        let layout = self.layouts.get(style(master, "page-layout-name")?)?;
        let mut p = Paper::default();
        for (i, name) in ["", "-left", "-first"].into_iter().enumerate() {
            let of = |kind: &str| inside(master, &format!("{kind}{name}")).filter(|b| style(b, "display") != Some("false")).map(|b| self.band(&b));
            (p.above[i], p.below[i]) = (of("header"), of("footer"));
        }
        // Without the usual ones there are none at all.
        for side in [&mut p.above, &mut p.below] {
            if side[0].is_none() {
                *side = Default::default();
            }
        }
        let high = |kind: &str| {
            let a = inside(layout, kind).and_then(|k| inside(&k, "header-footer-properties"));
            a.and_then(|a| a.attributes().find(|a| matches!(a.name(), "height" | "min-height")).and_then(|a| length(a.value()))).unwrap_or(0.0)
        };
        if let Some(l) = inside(layout, "page-layout-properties") {
            let fo = |k: &str| l.attribute((NS_FO, k)).and_then(length);
            let all = fo("margin").unwrap_or(20.0);
            p.size = (fo("page-width").unwrap_or(p.size.0), fo("page-height").unwrap_or(p.size.1));
            p.margins = [fo("margin-left").unwrap_or(all), fo("margin-top").unwrap_or(all), fo("margin-right").unwrap_or(all), fo("margin-bottom").unwrap_or(all)];
            if p.above[0].is_some() {
                p.head = p.margins[1];
                p.margins[1] += high("header-style");
            }
            if p.below[0].is_some() {
                p.foot = p.margins[3];
                p.margins[3] += high("footer-style");
            }
            let on = |w: &str| style(&l, "print").unwrap_or("").split_whitespace().any(|x| x == w);
            (p.grid, p.heads) = (on("grid"), on("headers"));
            p.across = style(&l, "print-page-order") == Some("ltr");
            p.first = style(&l, "first-page-number").and_then(|v| v.parse().ok());
            let count = |k: &str| style(&l, k).and_then(|v| v.parse::<u32>().ok());
            p.fit = match (count("scale-to-X"), count("scale-to-Y"), count("scale-to-pages")) {
                (None, None, None) => None,
                (None, None, Some(n)) => Some((1, n)),
                (x, y, _) => Some((x.unwrap_or(0), y.unwrap_or(0))).filter(|f| *f != (0, 0)),
            };
            p.scale = style(&l, "scale-to").and_then(|v| v.trim_end_matches('%').parse::<f32>().ok()).map(|v| v.round() as u32).filter(|v| p.fit.is_none() && (10..=400).contains(v) && *v != 100);
            p.middle = match style(&l, "table-centering") {
                Some("both") => (true, true),
                Some("horizontal") => (true, false),
                Some("vertical") => (false, true),
                _ => (false, false),
            };
        }
        for side in [&mut p.above, &mut p.below] {
            side[0] = side[0].take().filter(|b| !is_blank(b));
        }
        Some(p)
    }

    fn band(&self, n: &Node) -> Band {
        let mut out = Band::default();
        let mut parts = false;
        for (i, name) in ["region-left", "region-center", "region-right"].into_iter().enumerate() {
            if let Some(r) = inside(n, name) {
                (out[i], parts) = (self.pieces(&r), true);
            }
        }
        if !parts {
            out[1] = self.pieces(n);
        }
        out
    }

    fn pieces(&self, n: &Node) -> Vec<Piece> {
        let mut out: Vec<Piece> = Vec::new();
        for (i, p) in n.children().filter(|c| c.has_tag_name((NS_TEXT, "p"))).enumerate() {
            if i > 0 {
                let look = out.last().map(|l| l.look.clone()).unwrap_or_default();
                put(&mut out, What::Text("\n".into()), &look);
            }
            self.walk(&p, &Letters::default(), &mut out);
        }
        if is_blank(&[out.clone(), Vec::new(), Vec::new()]) {
            out.clear();
        }
        out
    }

    /// The letters of a cell that looks like `look`; `whole` is the workbook's font.
    pub fn runs(&self, cell: &Node, look: &Letters, whole: &(String, f32)) -> Vec<(String, Letters)> {
        let mut out: Vec<Piece> = Vec::new();
        for (i, p) in cell.children().filter(|c| c.has_tag_name((NS_TEXT, "p"))).enumerate() {
            if i > 0 {
                // Its line ends as the letters before it look.
                let last = out.last().map_or(look.clone(), |p| p.look.clone());
                put(&mut out, What::Text("\n".into()), &last);
            }
            self.walk(&p, look, &mut out);
        }
        let own = |mut l: Letters| {
            l.size = l.size.filter(|s| *s != whole.1);
            l.font = l.font.filter(|f| !f.eq_ignore_ascii_case(&whole.0));
            l
        };
        out.into_iter().filter_map(|p| match p.what { What::Text(t) => Some((t, own(p.look))), _ => None }).collect()
    }

    fn walk(&self, n: &Node, look: &Letters, out: &mut Vec<Piece>) {
        for c in n.children() {
            if let Some(t) = c.text().filter(|_| c.is_text()) {
                put(out, What::Text(t.into()), look);
                continue;
            }
            if c.tag_name().namespace() != Some(NS_TEXT) {
                continue;
            }
            let shows = c.attribute((NS_TEXT, "display"));
            match c.tag_name().name() {
                "span" => {
                    let own = c.attribute((NS_TEXT, "style-name")).and_then(|s| self.texts.get(s));
                    let look = own.map_or(look.clone(), |s| self.letters(s, look));
                    self.walk(&c, &look, out);
                }
                "s" => put(out, What::Text(" ".repeat(c.attribute((NS_TEXT, "c")).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).min(1000))), look),
                "tab" => put(out, What::Text("\t".into()), look),
                "line-break" => put(out, What::Text("\n".into()), look),
                "page-number" => put(out, What::Page, look),
                "page-count" => put(out, What::Pages, look),
                "date" => put(out, What::Date, look),
                "time" => put(out, What::Time, look),
                "sheet-name" => put(out, What::Sheet, look),
                "file-name" if shows == Some("path") => put(out, What::Folder, look),
                "file-name" if !matches!(shows, Some("name" | "name-and-extension")) => {
                    put(out, What::Folder, look);
                    put(out, What::File, look);
                }
                // What LibreOffice calls the title is the name of the file.
                "file-name" | "title" => put(out, What::File, look),
                _ => self.walk(&c, look, out),
            }
        }
    }

    fn letters(&self, s: &Node, on: &Letters) -> Letters {
        let mut l = on.clone();
        for p in s.children().filter(|p| p.has_tag_name((NS_STYLE, "text-properties"))) {
            let fo = |k: &str| p.attribute((NS_FO, k));
            l.b = fo("font-weight").map_or(l.b, |v| v == "bold");
            l.i = fo("font-style").map_or(l.i, |v| v == "italic");
            l.u = style(&p, "text-underline-style").map_or(l.u, |v| v != "none");
            l.s = style(&p, "text-line-through-style").map_or(l.s, |v| v != "none");
            if let Some(c) = fo("color") {
                l.color = clean_color(c).filter(|c| c != "#000000");
            }
            if let Some(v) = style(&p, "text-position") {
                l.raised = if v.starts_with("super") { 1 } else if v.starts_with("sub") { -1 } else { v.split('%').next().and_then(|v| v.trim().parse::<f32>().ok()).map_or(0, |v| if v > 0.0 { 1 } else if v < 0.0 { -1 } else { 0 }) };
            }
            let mut f = CellFormat { size: l.size, font: l.font.clone(), ..Default::default() };
            read_text_font(&p, &self.faces, &mut f);
            (l.size, l.font) = (f.size, f.font);
        }
        l
    }
}

/// One more piece; letters go on what is there when they look like it.
fn put(out: &mut Vec<Piece>, what: What, look: &Letters) {
    if let What::Text(t) = &what {
        if t.is_empty() {
            return;
        }
        if let Some(Piece { what: What::Text(had), .. }) = out.last_mut().filter(|l| l.look == *look) {
            had.push_str(t);
            return;
        }
    }
    out.push(Piece { what, look: look.clone() });
}

fn areas(list: &str) -> Vec<(crate::engine::Pos, crate::engine::Pos)> {
    let mut quoted = false;
    let split = |s: &str, by: char| -> Vec<String> {
        quoted = false;
        s.split(|c: char| {
            quoted ^= c == '\'';
            !quoted && c == by
        })
        .map(str::to_string)
        .collect()
    };
    let mut split = split;
    let cell = |s: &str| crate::engine::parse_ref(&split_ref_part(s).1.replace('$', ""));
    split(list, ' ').iter().filter(|a| !a.is_empty()).filter_map(|a| {
        let ends = split(a, ':');
        let from = cell(ends.first()?)?;
        Some((from, ends.get(1).map_or(Some(from), |b| cell(b))?))
    }).collect()
}

/// The protection of a sheet or of the workbook.
pub fn guard(n: &Node, says: &str) -> Option<Guard> {
    if n.attribute((NS_TABLE, says)) != Some("true") {
        return None;
    }
    let mut g = Guard::default();
    if let Some(k) = n.attribute((NS_TABLE, "protection-key")) {
        let twice = n.attribute((NS_TABLE, "protection-key-digest-algorithm-2"));
        let by = n.attribute((NS_TABLE, "protection-key-digest-algorithm"));
        match (by, twice) {
            (Some(LEGACY), None) => g.hash = two_bytes(k),
            _ => {
                g.strong.push((KEY.into(), k.into()));
                g.strong.extend(by.map(|a| (format!("{KEY}-digest-algorithm"), a.to_string())));
                g.strong.extend(twice.map(|a| (format!("{KEY}-digest-algorithm-2"), a.to_string())));
            }
        }
    }
    if let Some(may) = inside(n, "table-protection") {
        for (here, there) in MAY {
            if let Some(v) = may.attributes().find(|a| a.name() == here) {
                g.not.insert(there.into(), v.value() != "true");
            }
        }
    }
    g.usual();
    Some(g)
}

const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn two_bytes(k: &str) -> Option<u16> {
    let n: Vec<u32> = k.trim().bytes().filter(|b| *b != b'=').map(|b| DIGITS.iter().position(|d| *d == b).map(|p| p as u32)).collect::<Option<_>>()?;
    let [a, b, c] = n[..] else { return None };
    Some((a << 10 | b << 4 | c >> 2) as u16)
}

/// The groups and the lines on every page that a table's rows, or columns, are within.
#[derive(Default)]
pub struct Held {
    pub groups: Vec<Group>,
    by: HashMap<NodeId, usize>,
    pub each: Option<(u32, u32)>,
}

impl Held {
    /// `n`: a line, or several, by index.
    pub fn add(&mut self, n: &Node, from: u32, to: u32) {
        let mut around: Vec<Node> = n.ancestors().skip(1).take_while(|a| !a.has_tag_name((NS_TABLE, "table"))).collect();
        around.reverse();
        let mut depth = 0;
        for a in around {
            match a.tag_name().name() {
                "table-row-group" | "table-column-group" => {
                    depth += 1;
                    let i = *self.by.entry(a.id()).or_insert_with(|| {
                        self.groups.push(Group { from, to, depth, folded: a.attribute((NS_TABLE, "display")) == Some("false") });
                        self.groups.len() - 1
                    });
                    self.groups[i].to = to;
                }
                "table-header-rows" | "table-header-columns" => self.each = Some((self.each.map_or(from, |e| e.0), to)),
                _ => {}
            }
        }
    }

    pub fn done(mut self) -> (Vec<Group>, Option<(u32, u32)>) {
        self.groups.sort_by_key(|g| (g.from, g.depth));
        (self.groups, self.each)
    }
}

// ---------- writing ----------

/// What is written for sheets outside of their tables.
#[derive(Default)]
pub struct Made {
    /// The styles of the tables.
    pub tables: String,
    texts: Vec<Letters>,
    pub layouts: String,
    pub masters: String,
}

fn mm(v: f32) -> String {
    format!("{:.2}mm", v.max(0.0))
}

impl Made {
    /// The style of sheet `i`, by name.
    pub fn sheet(&mut self, s: &Sheet, i: usize) -> String {
        let (name, u) = (format!("ta{}", i + 1), &s.setup);
        let master = u.paper.as_ref().map(|p| self.paper(p, i)).map_or(String::new(), |m| format!(" style:master-page-name=\"{m}\""));
        let tab = u.tab.as_ref().map_or(String::new(), |c| format!(" table:tab-color=\"{c}\""));
        self.tables.push_str(&format!(
            "<style:style style:name=\"{name}\" style:family=\"table\"{master}><style:table-properties table:display=\"{}\" style:writing-mode=\"{}\"{tab}/></style:style>",
            !s.hidden,
            if u.leftward { "rl-tb" } else { "lr-tb" }
        ));
        name
    }

    fn paper(&mut self, p: &Paper, i: usize) -> String {
        let (layout, master) = (format!("pm{}", i + 1), format!("Page{}", i + 1));
        let has = |b: &[Option<Band>; 3]| b.iter().any(Option::is_some);
        let (above, below) = (has(&p.above), has(&p.below));
        let (top, foot) = (if above { p.head.min(p.margins[1]) } else { p.margins[1] }, if below { p.foot.min(p.margins[3]) } else { p.margins[3] });
        let mut a = format!(
            " fo:page-width=\"{}\" fo:page-height=\"{}\" style:print-orientation=\"{}\" fo:margin-left=\"{}\" fo:margin-top=\"{}\" fo:margin-right=\"{}\" fo:margin-bottom=\"{}\"",
            mm(p.size.0), mm(p.size.1), if p.size.0 > p.size.1 { "landscape" } else { "portrait" }, mm(p.margins[0]), mm(top), mm(p.margins[2]), mm(foot)
        );
        a.push_str(&format!(" style:print=\"{}{}objects charts drawings zero-values\"", if p.heads { "headers " } else { "" }, if p.grid { "grid " } else { "" }));
        a.push_str(&format!(" style:print-page-order=\"{}\" style:first-page-number=\"{}\"", if p.across { "ltr" } else { "ttb" }, p.first.map_or("continue".into(), |n| n.to_string())));
        match (p.fit, p.scale) {
            (Some((x, y)), _) => a.push_str(&format!(" style:scale-to-X=\"{x}\" style:scale-to-Y=\"{y}\"")),
            (_, Some(v)) => a.push_str(&format!(" style:scale-to=\"{v}%\"")),
            _ => {}
        }
        if let Some(v) = match p.middle { (true, true) => Some("both"), (true, _) => Some("horizontal"), (_, true) => Some("vertical"), _ => None } {
            a.push_str(&format!(" style:table-centering=\"{v}\""));
        }
        let area = |on: bool, kind: &str, high: f32, gap: &str| if on { format!("<style:{kind}-style><style:header-footer-properties svg:height=\"{}\" fo:margin-left=\"0mm\" fo:margin-right=\"0mm\" fo:margin-{gap}=\"0mm\"/></style:{kind}-style>", mm(high)) } else { format!("<style:{kind}-style/>") };
        self.layouts.push_str(&format!(
            "<style:page-layout style:name=\"{layout}\"><style:page-layout-properties{a}/>{}{}</style:page-layout>",
            area(above, "header", p.margins[1] - top, "bottom"),
            area(below, "footer", p.margins[3] - foot, "top")
        ));
        let mut m = format!("<style:master-page style:name=\"{master}\" style:page-layout-name=\"{layout}\">");
        for (kind, list) in [("header", &p.above), ("footer", &p.below)] {
            if !has(list) {
                m.push_str(&format!("<style:{kind} style:display=\"false\"><text:p/></style:{kind}>"));
                continue;
            }
            let none = Band::default();
            for (which, b) in [("", Some(list[0].as_ref().unwrap_or(&none))), ("-left", list[1].as_ref()), ("-first", list[2].as_ref())] {
                if let Some(b) = b {
                    let parts: String = b.iter().zip(["left", "center", "right"]).map(|(l, side)| format!("<style:region-{side}>{}</style:region-{side}>", self.lines(l))).collect();
                    m.push_str(&format!("<style:{kind}{which}>{parts}</style:{kind}{which}>"));
                }
            }
        }
        self.masters.push_str(&(m + "</style:master-page>"));
        master
    }

    fn lines(&mut self, list: &[Piece]) -> String {
        let mut out = String::from("<text:p>");
        for p in list {
            let span = if p.look == Letters::default() {
                None
            } else {
                let i = self.texts.iter().position(|l| *l == p.look).unwrap_or_else(|| {
                    self.texts.push(p.look.clone());
                    self.texts.len() - 1
                });
                Some(format!("<text:span text:style-name=\"MT{}\">", i + 1))
            };
            let mut dressed = |xml: &str| match &span {
                Some(s) if !xml.is_empty() => out.push_str(&format!("{s}{xml}</text:span>")),
                _ => out.push_str(xml),
            };
            match &p.what {
                What::Text(t) => {
                    for (i, line) in t.split('\n').enumerate() {
                        if i > 0 {
                            dressed("\u{1}");
                        }
                        dressed(&spaced(line));
                    }
                }
                What::Page => dressed("<text:page-number>1</text:page-number>"),
                What::Pages => dressed("<text:page-count>1</text:page-count>"),
                What::Date => dressed("<text:date/>"),
                What::Time => dressed("<text:time/>"),
                What::File => dressed("<text:file-name text:display=\"name-and-extension\"/>"),
                What::Folder => dressed("<text:file-name text:display=\"path\"/>"),
                What::Sheet => dressed("<text:sheet-name/>"),
            }
            if let Some(s) = &span {
                out = out.replace(&format!("{s}\u{1}</text:span>"), "\u{1}");
            }
        }
        out.replace('\u{1}', "</text:p><text:p>") + "</text:p>"
    }

    /// The styles of letters above and below pages.
    pub fn texts(&self) -> String {
        let one = |(i, l): (usize, &Letters)| {
            let mut a = String::new();
            for (on, css) in [(l.b, " fo:font-weight=\"bold\""), (l.i, " fo:font-style=\"italic\""), (l.u, " style:text-underline-style=\"solid\""), (l.s, " style:text-line-through-style=\"solid\"")] {
                a.push_str(if on { css } else { "" });
            }
            if let Some(v) = l.size {
                a.push_str(&format!(" fo:font-size=\"{v}pt\""));
            }
            if let Some(f) = &l.font {
                a.push_str(&format!(" fo:font-family=\"{}\"", xml_escape(&format!("'{f}'"))));
            }
            if let Some(c) = &l.color {
                a.push_str(&format!(" fo:color=\"{c}\""));
            }
            if l.raised != 0 {
                a.push_str(&format!(" style:text-position=\"{} 58%\"", if l.raised > 0 { "super" } else { "sub" }));
            }
            format!("<style:style style:name=\"MT{}\" style:family=\"text\"><style:text-properties{a}/></style:style>", i + 1)
        };
        self.texts.iter().enumerate().map(one).collect()
    }
}

/// Attributes of a protected sheet, or of the workbook.
pub fn key(g: &Guard, says: &str) -> String {
    let mut a = format!(" table:{says}=\"true\"");
    if let Some(h) = g.hash {
        let h = u32::from(h) << 2;
        let digit = |n: u32| char::from(DIGITS[(n & 63) as usize]);
        a.push_str(&format!(" {KEY}=\"{}{}{}=\" {KEY}-digest-algorithm=\"{LEGACY}\"", digit(h >> 12), digit(h >> 6), digit(h)));
    }
    for (k, v) in g.strong.iter().filter(|k| k.0.starts_with(KEY)) {
        a.push_str(&format!(" {k}=\"{}\"", xml_escape(v)));
    }
    a
}

/// Attributes of the table of a sheet.
pub fn table(s: &Sheet) -> String {
    let mut a = s.setup.guard.as_ref().map(|g| key(g, "protected")).unwrap_or_default();
    if !s.setup.areas.is_empty() {
        let all: Vec<String> = s.setup.areas.iter().map(|(a, b)| range_address(&s.name, *a, *b)).collect();
        a.push_str(&format!(" table:print-ranges=\"{}\"", xml_escape(&all.join(" "))));
    }
    a
}

/// What may be done on a protected sheet, as the first element of its table.
pub fn may(s: &Setup) -> String {
    let Some(g) = &s.guard else { return String::new() };
    let all: String = MAY.iter().filter(|m| !g.forbids(m.1)).map(|m| format!(" loext:{}=\"true\"", m.0)).collect();
    format!("<loext:table-protection{all}/>")
}

/// Whether something of a protection has no place in this format.
pub fn loses(g: &Guard) -> (bool, bool) {
    let known = |k: &str| MAY.iter().any(|m| m.1 == k) || matches!(k, "objects" | "scenarios");
    (g.strong.iter().any(|k| !k.0.starts_with(KEY)), g.not.keys().any(|k| !known(k)))
}

/// Opens and closes what is around lines, as they are written one after the other.
pub struct Around<'s> {
    groups: Vec<&'s Group>,
    each: Option<(u32, u32)>,
    word: &'static str,
    open: Vec<&'s Group>,
    head: bool,
}

impl<'s> Around<'s> {
    /// `word`: `row` or `column`.
    pub fn new(groups: &'s [Group], each: Option<(u32, u32)>, word: &'static str) -> Around<'s> {
        let mut groups: Vec<&Group> = groups.iter().collect();
        groups.sort_by_key(|g| std::cmp::Reverse((g.from, g.depth)));
        Around { groups, each, word, open: Vec::new(), head: false }
    }

    /// The lines at which something begins or ends.
    pub fn cuts(groups: &[Group], each: Option<(u32, u32)>) -> BTreeSet<u32> {
        groups.iter().flat_map(|g| [g.from, g.to + 1]).chain(each.into_iter().flat_map(|e| [e.0, e.1 + 1])).collect()
    }

    /// Before line `i` is written; `None`: after the last.
    pub fn at(&mut self, i: Option<u32>) -> String {
        let mut s = String::new();
        let w = self.word;
        let ends = |g: &Group| i.is_none_or(|i| i > g.to);
        let begins = |g: &Group| i.is_some_and(|i| i >= g.from);
        let head = i.zip(self.each).is_some_and(|(i, e)| (e.0..=e.1).contains(&i));
        let moves = self.open.iter().any(|g| ends(g)) || self.groups.last().is_some_and(|g| begins(g));
        if self.head && (!head || moves) {
            s.push_str(&format!("</table:table-header-{w}s>"));
            self.head = false;
        }
        while self.open.last().is_some_and(|g| ends(g)) {
            self.open.pop();
            s.push_str(&format!("</table:table-{w}-group>"));
        }
        while let Some(g) = self.groups.pop_if(|g| begins(g)) {
            if ends(g) {
                continue;
            }
            s.push_str(&format!("<table:table-{w}-group{}>", if g.folded { " table:display=\"false\"" } else { "" }));
            self.open.push(g);
        }
        if head && !self.head {
            s.push_str(&format!("<table:table-header-{w}s>"));
            self.head = true;
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_password_hash_is_two_bytes() {
        let g = Guard { hash: Some(0xcc1a), ..Default::default() };
        let k = key(&g, "protected");
        let at = k.find("key=\"").unwrap() + 5;
        assert_eq!(&k[at..at + 4], "zBo=");
        assert_eq!(two_bytes("zBo="), Some(0xcc1a));
    }

    #[test]
    fn groups_and_heads_nest() {
        let g = [Group { from: 1, to: 4, depth: 1, folded: false }, Group { from: 2, to: 2, depth: 2, folded: true }];
        let mut a = Around::new(&g, Some((0, 1)), "row");
        let all: Vec<String> = (0..6).map(|i| a.at(Some(i))).collect();
        assert_eq!(all[0], "<table:table-header-rows>");
        assert_eq!(all[1], "</table:table-header-rows><table:table-row-group><table:table-header-rows>");
        assert_eq!(all[2], "</table:table-header-rows><table:table-row-group table:display=\"false\">");
        assert_eq!((all[3].as_str(), all[4].as_str(), all[5].as_str()), ("</table:table-row-group>", "", "</table:table-row-group>"));
        assert_eq!(a.at(None), "");
    }

    #[test]
    fn printed_areas_of_sheets_with_spaces() {
        let a = areas("'My: sheet'.A1:'My: sheet'.C9 $Two.$B$2");
        assert_eq!((a.len(), a[0].1.row, a[1].0.col), (2, 9, 1));
    }
}
