//! The setup of a sheet in `.xlsx`.

use std::collections::{BTreeMap, BTreeSet};

use roxmltree::Node;

use super::{groups, is_blank, length, Band, Guard, Letters, Paper, Piece, Setup, What};
use crate::engine::{Pos, MAX_COLS};
use crate::workbook::{clean_color, xml_escape, Sheet};
use crate::xlsx::{attr, child, children, color_of, unescaped, Theme, NS_MAIN};

const INCH: f32 = 25.4;
/// Papers by number, upright.
const PAPERS: [(u32, f32, f32); 22] = [
    (9, 210.0, 297.0), (1, 215.9, 279.4), (5, 215.9, 355.6), (8, 297.0, 420.0), (11, 148.0, 210.0), (70, 105.0, 148.0), (3, 279.4, 431.8), (6, 139.7, 215.9), (7, 184.15, 266.7), (12, 250.0, 353.0), (13, 176.0, 250.0),
    (14, 215.9, 330.2), (15, 215.0, 275.0), (20, 104.775, 241.3), (27, 110.0, 220.0), (28, 162.0, 229.0), (31, 114.0, 162.0), (37, 98.425, 190.5), (43, 100.0, 148.0), (66, 420.0, 594.0), (4, 279.4, 431.8), (2, 215.9, 279.4),
];
const PASSWORD: [&str; 4] = ["algorithmName", "hashValue", "saltValue", "spinCount"];

fn yes(n: &Node, name: &str, or: bool) -> bool {
    attr(n, name).map_or(or, |v| matches!(v, "1" | "true" | "on"))
}

fn number<T: std::str::FromStr>(n: &Node, name: &str) -> Option<T> {
    attr(n, name)?.trim().parse().ok()
}

pub fn read(root: &Node, theme: &Theme) -> Setup {
    let of = |name: &str| child(root, NS_MAIN, name);
    let mut out = Setup::default();
    let props = of("sheetPr");
    out.tab = props.and_then(|p| color_of(child(&p, NS_MAIN, "tabColor"), theme, &[]));
    if let Some(v) = of("sheetViews").and_then(|v| child(&v, NS_MAIN, "sheetView")) {
        out.no_grid = !yes(&v, "showGridLines", true);
        out.no_heads = !yes(&v, "showRowColHeaders", true);
        out.leftward = yes(&v, "rightToLeft", false);
        out.zoom = number(&v, "zoomScale").filter(|z| (10..=400).contains(z) && *z != 100);
    }
    // The line that says a group is closed is after it, or before.
    let below = |name: &str| props.and_then(|p| child(&p, NS_MAIN, "outlinePr")).is_none_or(|o| yes(&o, name, true));
    let shut = |marks: &BTreeSet<u32>, hidden: &BTreeSet<u32>, after: bool, a: u32, b: u32| (if after { marks.contains(&(b + 1)) } else { a > 0 && marks.contains(&(a - 1)) }) && (a..=b).all(|i| hidden.contains(&i));
    let (mut depths, mut folded, mut hidden) = (BTreeMap::new(), BTreeSet::new(), BTreeSet::new());
    let line = |n: &Node, i: u32, depths: &mut BTreeMap<u32, u8>, folded: &mut BTreeSet<u32>, hidden: &mut BTreeSet<u32>| {
        if let Some(d) = number::<u8>(n, "outlineLevel").filter(|d| *d > 0) {
            depths.insert(i, d.min(7));
        }
        if yes(n, "collapsed", false) {
            folded.insert(i);
        }
        if yes(n, "hidden", false) {
            hidden.insert(i);
        }
    };
    if let Some(cols) = of("cols") {
        for c in children(&cols, NS_MAIN, "col") {
            let (Some(a), Some(b)) = (number::<u32>(&c, "min"), number::<u32>(&c, "max")) else { continue };
            (a.max(1)..=b.min(MAX_COLS)).for_each(|i| line(&c, i - 1, &mut depths, &mut folded, &mut hidden));
        }
    }
    out.cols = groups(&depths, &|a, b| shut(&folded, &hidden, below("summaryRight"), a, b));
    (depths, folded, hidden) = Default::default();
    if let Some(data) = of("sheetData") {
        let mut next = 1;
        for r in children(&data, NS_MAIN, "row") {
            let i = number::<u32>(&r, "r").unwrap_or(next).max(1);
            next = i + 1;
            line(&r, i - 1, &mut depths, &mut folded, &mut hidden);
        }
    }
    out.rows = groups(&depths, &|a, b| shut(&folded, &hidden, below("summaryBelow"), a, b));
    if let Some(p) = of("sheetProtection").filter(|p| yes(p, "sheet", false)) {
        let mut g = Guard { hash: attr(&p, "password").and_then(|h| u16::from_str_radix(h, 16).ok()).filter(|h| *h != 0), ..Default::default() };
        for a in p.attributes() {
            if PASSWORD.contains(&a.name()) {
                g.strong.push((a.name().into(), a.value().into()));
            } else if !matches!(a.name(), "password" | "sheet") {
                g.not.insert(a.name().into(), matches!(a.value(), "1" | "true"));
            }
        }
        g.usual();
        out.guard = Some(g);
    }
    for (name, list) in [("rowBreaks", &mut out.row_breaks), ("colBreaks", &mut out.col_breaks)] {
        let all = child(root, NS_MAIN, name);
        list.extend(all.iter().flat_map(|b| children(b, NS_MAIN, "brk")).filter(|b| yes(b, "man", false)).filter_map(|b| number::<u32>(&b, "id")).filter(|n| *n > 0));
    }
    out.paper = paper(root, props);
    out
}

fn paper(root: &Node, props: Option<Node>) -> Option<Paper> {
    let of = |name: &str| child(root, NS_MAIN, name);
    let mut p = Paper::default();
    let plain = p.clone();
    if let Some(m) = of("pageMargins") {
        let mm = |name: &str, or: f32| number::<f32>(&m, name).map_or(or, |v| v.clamp(0.0, 40.0) * INCH);
        p.margins = [mm("left", p.margins[0]), mm("top", p.margins[1]), mm("right", p.margins[2]), mm("bottom", p.margins[3])];
        (p.head, p.foot) = (mm("header", p.head), mm("footer", p.foot));
    }
    if let Some(o) = of("printOptions") {
        p.middle = (yes(&o, "horizontalCentered", false), yes(&o, "verticalCentered", false));
        (p.grid, p.heads) = (yes(&o, "gridLines", false), yes(&o, "headings", false));
    }
    let set = of("pageSetup");
    if let Some(s) = set {
        let named = number::<u32>(&s, "paperSize").unwrap_or(1);
        let known = PAPERS.iter().find(|x| x.0 == named).map(|x| (x.1, x.2));
        let own = attr(&s, "paperWidth").and_then(length).zip(attr(&s, "paperHeight").and_then(length));
        let (w, h) = own.or(known).unwrap_or(plain.size);
        p.size = if attr(&s, "orientation") == Some("landscape") { (h, w) } else { (w, h) };
        p.scale = number::<u32>(&s, "scale").filter(|v| (10..=400).contains(v) && *v != 100);
        p.across = attr(&s, "pageOrder") == Some("overThenDown");
        p.first = number::<u32>(&s, "firstPageNumber").filter(|_| yes(&s, "useFirstPageNumber", false));
    }
    if props.and_then(|p| child(&p, NS_MAIN, "pageSetUpPr")).is_some_and(|f| yes(&f, "fitToPage", false)) {
        let many = |name: &str| set.and_then(|s| number::<u32>(&s, name)).unwrap_or(1);
        p.fit = Some((many("fitToWidth"), many("fitToHeight")));
        p.scale = None;
    }
    if let Some(h) = of("headerFooter") {
        let (odd, first) = (yes(&h, "differentOddEven", false), yes(&h, "differentFirst", false));
        let band = |name: &str, on: bool| on.then(|| read_band(&unescaped(child(&h, NS_MAIN, name).and_then(|n| n.text()).unwrap_or(""))));
        p.above = [band("oddHeader", true).filter(|b| !is_blank(b)), band("evenHeader", odd), band("firstHeader", first)];
        p.below = [band("oddFooter", true).filter(|b| !is_blank(b)), band("evenFooter", odd), band("firstFooter", first)];
    }
    // How far from the edge nothing is does not matter.
    for (list, at, was) in [(&p.above, &mut p.head, plain.head), (&p.below, &mut p.foot, plain.foot)] {
        if list.iter().all(Option::is_none) {
            *at = was;
        }
    }
    (set.is_some() || p != plain).then_some(p)
}

fn read_band(s: &str) -> Band {
    let mut out = Band::default();
    let (mut at, mut look, mut text) = (1, Letters::default(), String::new());
    let mut rest = s.chars().peekable();
    fn flush(out: &mut Vec<Piece>, look: &Letters, text: &mut String) {
        if !text.is_empty() {
            out.push(Piece { what: What::Text(std::mem::take(text)), look: look.clone() });
        }
    }
    while let Some(c) = rest.next() {
        if c != '&' {
            text.push(if c == '\r' { '\n' } else { c });
            continue;
        }
        let Some(code) = rest.next() else { break };
        if code == '&' {
            text.push('&');
            continue;
        }
        flush(&mut out[at], &look, &mut text);
        let mut field = |what: What| out[at].push(Piece { what, look: look.clone() });
        match code.to_ascii_uppercase() {
            'L' | 'C' | 'R' => {
                at = match code.to_ascii_uppercase() { 'L' => 0, 'C' => 1, _ => 2 };
                look = Letters::default();
            }
            'P' => field(What::Page),
            'N' => field(What::Pages),
            'D' => field(What::Date),
            'T' => field(What::Time),
            'F' => field(What::File),
            'Z' => field(What::Folder),
            'A' => field(What::Sheet),
            'B' => look.b = !look.b,
            'I' => look.i = !look.i,
            'U' | 'E' => look.u = !look.u,
            'S' => look.s = !look.s,
            'X' => look.raised = if look.raised == 1 { 0 } else { 1 },
            'Y' => look.raised = if look.raised == -1 { 0 } else { -1 },
            '"' => {
                let name: String = rest.by_ref().take_while(|c| *c != '"').collect();
                let (font, style) = name.split_once(',').unwrap_or((&name, ""));
                look.font = Some(font.trim().to_string()).filter(|f| !f.is_empty() && f != "-");
                let style = style.to_lowercase();
                (look.b, look.i) = (style.contains("bold"), style.contains("italic") || style.contains("oblique"));
            }
            'K' => {
                let v: String = rest.by_ref().take(6).collect();
                // One of the theme is `01+000`: the letters stay as they are.
                look.color = clean_color(&format!("#{v}")).filter(|c| c != "#000000");
            }
            d if d.is_ascii_digit() => {
                let mut n = String::from(d);
                while let Some(d) = rest.next_if(|c| c.is_ascii_digit()) {
                    n.push(d);
                }
                look.size = n.parse().ok().filter(|n| (1.0..=400.0).contains(n));
            }
            _ => {}
        }
    }
    flush(&mut out[at], &look, &mut text);
    out
}

fn band_code(b: &Band) -> String {
    let mut out = String::new();
    for (list, side) in b.iter().zip(["&L", "&C", "&R"]).filter(|b| !b.0.is_empty()) {
        out.push_str(side);
        let mut now = Letters::default();
        for p in list {
            let l = &p.look;
            let sized = l.size != now.size;
            if sized {
                out.push_str(&format!("&{}", l.size.unwrap_or(11.0).round()));
            }
            // A name also ends the number before it.
            if l.font != now.font || sized {
                let style = match (l.b, l.i) {
                    (true, true) => "Bold Italic",
                    (true, false) => "Bold",
                    (false, true) => "Italic",
                    _ => "Regular",
                };
                out.push_str(&format!("&\"{},{style}\"", l.font.as_deref().unwrap_or("-")));
                (now.b, now.i) = (l.b, l.i);
            }
            for (on, was, code) in [(l.b, now.b, "&B"), (l.i, now.i, "&I"), (l.u, now.u, "&U"), (l.s, now.s, "&S")] {
                if on != was {
                    out.push_str(code);
                }
            }
            if l.raised != now.raised {
                let code = |r: i8| if r > 0 { "&X" } else { "&Y" };
                out.push_str(if l.raised == 0 { code(now.raised) } else { code(l.raised) });
            }
            if l.color != now.color {
                out.push_str(&format!("&K{}", l.color.as_deref().unwrap_or("#000000").trim_start_matches('#').to_uppercase()));
            }
            now = l.clone();
            match &p.what {
                What::Text(t) => out.push_str(&t.replace('&', "&&")),
                What::Page => out.push_str("&P"),
                What::Pages => out.push_str("&N"),
                What::Date => out.push_str("&D"),
                What::Time => out.push_str("&T"),
                What::File => out.push_str("&F"),
                What::Folder => out.push_str("&Z"),
                What::Sheet => out.push_str("&A"),
            }
        }
    }
    out
}

/// What goes before everything else of a sheet.
pub fn head(s: &Setup) -> String {
    let tab = s.tab.as_ref().map(|c| format!("<tabColor rgb=\"FF{}\"/>", c.trim_start_matches('#').to_uppercase())).unwrap_or_default();
    let fit = if s.paper.as_ref().is_some_and(|p| p.fit.is_some()) { "<pageSetUpPr fitToPage=\"1\"/>" } else { "" };
    if tab.is_empty() && fit.is_empty() { String::new() } else { format!("<sheetPr>{tab}{fit}</sheetPr>") }
}

/// Attributes of its view.
pub fn view(s: &Setup) -> String {
    let mut a = String::new();
    for (on, words) in [(s.no_grid, " showGridLines=\"0\""), (s.no_heads, " showRowColHeaders=\"0\""), (s.leftward, " rightToLeft=\"1\"")] {
        a.push_str(if on { words } else { "" });
    }
    if let Some(z) = s.zoom {
        a.push_str(&format!(" zoomScale=\"{z}\" zoomScaleNormal=\"{z}\""));
    }
    a
}

/// How deep its groups go, for the element with the usual sizes.
pub fn depths(s: &Setup) -> String {
    let most = |g: &[super::Group]| g.iter().map(|g| g.depth).max().unwrap_or(0);
    [(most(&s.rows), "outlineLevelRow"), (most(&s.cols), "outlineLevelCol")].iter().filter(|d| d.0 > 0).map(|(n, k)| format!(" {k}=\"{n}\"")).collect()
}

/// Attributes of line `i` for the groups it is in or after.
pub fn line(list: &[super::Group], i: u32) -> String {
    let d = super::depth(list, i);
    let folded = i > 0 && list.iter().any(|g| g.folded && g.to + 1 == i);
    format!("{}{}", if d > 0 { format!(" outlineLevel=\"{d}\"") } else { String::new() }, if folded { " collapsed=\"1\"" } else { "" })
}

/// Lines that have to be there for their groups.
pub fn lines(list: &[super::Group]) -> BTreeSet<u32> {
    list.iter().flat_map(|g| (g.from..=g.to).take(100_000).chain(g.folded.then_some(g.to + 1))).collect()
}

pub fn guard(s: &Setup) -> String {
    let Some(g) = &s.guard else { return String::new() };
    let mut a = String::new();
    for (k, v) in g.strong.iter().filter(|k| !k.0.contains(':')) {
        a.push_str(&format!(" {k}=\"{}\"", xml_escape(v)));
    }
    if let Some(h) = g.hash {
        a.push_str(&format!(" password=\"{h:04X}\""));
    }
    a.push_str(" sheet=\"1\"");
    // Whoever says nothing of these does not have them protected.
    for (k, v) in &g.not {
        a.push_str(&format!(" {k}=\"{}\"", u8::from(*v)));
    }
    format!("<sheetProtection{a}/>")
}

/// The paper, and where its pages end.
pub fn page(s: &Setup) -> String {
    let own = Paper::default();
    let p = s.paper.as_ref().unwrap_or(&own);
    let mut out = String::new();
    let on = |b: bool, words: &'static str| if b { words } else { "" };
    let options = [on(p.middle.0, " horizontalCentered=\"1\""), on(p.middle.1, " verticalCentered=\"1\""), on(p.heads, " headings=\"1\""), on(p.grid, " gridLines=\"1\"")].concat();
    if !options.is_empty() {
        out.push_str(&format!("<printOptions{options}/>"));
    }
    let inch = |v: f32| format!("{}", (v / INCH * 10_000.0).round() / 10_000.0);
    out.push_str(&format!("<pageMargins left=\"{}\" right=\"{}\" top=\"{}\" bottom=\"{}\" header=\"{}\" footer=\"{}\"/>", inch(p.margins[0]), inch(p.margins[2]), inch(p.margins[1]), inch(p.margins[3]), inch(p.head), inch(p.foot)));
    if s.paper.is_some() {
        let turned = p.size.0 > p.size.1;
        let (w, h) = if turned { (p.size.1, p.size.0) } else { p.size };
        let mut a = match PAPERS.iter().find(|x| (x.1 - w).abs() < 1.0 && (x.2 - h).abs() < 1.0) {
            Some(x) => format!(" paperSize=\"{}\"", x.0),
            None => format!(" paperSize=\"0\" paperWidth=\"{w:.1}mm\" paperHeight=\"{h:.1}mm\""),
        };
        if let Some(v) = p.scale {
            a.push_str(&format!(" scale=\"{v}\""));
        }
        if let Some(n) = p.first {
            a.push_str(&format!(" firstPageNumber=\"{n}\""));
        }
        if let Some((x, y)) = p.fit {
            a.push_str(&format!(" fitToWidth=\"{x}\" fitToHeight=\"{y}\""));
        }
        a.push_str(on(p.across, " pageOrder=\"overThenDown\""));
        a.push_str(&format!(" orientation=\"{}\"", if turned { "landscape" } else { "portrait" }));
        a.push_str(on(p.first.is_some(), " useFirstPageNumber=\"1\""));
        out.push_str(&format!("<pageSetup{a}/>"));
        let mut own = String::new();
        let has = |i: usize| p.above[i].is_some() || p.below[i].is_some();
        let names = [["oddHeader", "evenHeader", "firstHeader"], ["oddFooter", "evenFooter", "firstFooter"]];
        for i in 0..3 {
            for (list, names) in [&p.above, &p.below].into_iter().zip(names) {
                // Pages that are apart are so above and below.
                if let Some(b) = list[i].as_ref().or(list[0].as_ref().filter(|_| has(i))) {
                    own.push_str(&format!("<{0}>{1}</{0}>", names[i], xml_escape(&band_code(b))));
                }
            }
        }
        if !own.is_empty() {
            out.push_str(&format!("<headerFooter{}{}>{own}</headerFooter>", on(has(1), " differentOddEven=\"1\""), on(has(2), " differentFirst=\"1\"")));
        }
    }
    for (name, list, max) in [("rowBreaks", &s.row_breaks, 16383), ("colBreaks", &s.col_breaks, 1_048_575)] {
        if !list.is_empty() {
            let all: String = list.iter().map(|i| format!("<brk id=\"{i}\" max=\"{max}\" man=\"1\"/>")).collect();
            out.push_str(&format!("<{name} count=\"{0}\" manualBreakCount=\"{0}\">{all}</{name}>", list.len()));
        }
    }
    out
}

/// What is printed and what is on every page, as names of the workbook.
pub fn names(s: &Sheet, i: usize) -> String {
    let mut out = String::new();
    let sheet = xml_escape(&crate::engine::quote_sheet(&s.name));
    let abs = |p: Pos| format!("${}${}", crate::engine::col_name(p.col), p.row);
    if !s.setup.areas.is_empty() {
        let all: Vec<String> = s.setup.areas.iter().map(|(a, b)| format!("{sheet}!{}:{}", abs(*a), abs(*b))).collect();
        out.push_str(&format!("<definedName name=\"_xlnm.Print_Area\" localSheetId=\"{i}\">{}</definedName>", all.join(",")));
    }
    let cols = s.setup.each_cols.map(|(a, b)| format!("{sheet}!${}:${}", crate::engine::col_name(a), crate::engine::col_name(b)));
    let rows = s.setup.each_rows.map(|(a, b)| format!("{sheet}!${}:${}", a + 1, b + 1));
    let all: Vec<String> = cols.into_iter().chain(rows).collect();
    if !all.is_empty() {
        out.push_str(&format!("<definedName name=\"_xlnm.Print_Titles\" localSheetId=\"{i}\">{}</definedName>", all.join(",")));
    }
    out
}

/// Takes such a name in: what of it stands after the sheets.
pub fn read_name(s: &mut Setup, name: &str, body: &str) {
    let mut quoted = false;
    let parts = body.split(|c: char| {
        quoted ^= c == '\'';
        !quoted && c == ','
    });
    for p in parts {
        let r = p.rsplit('!').next().unwrap_or("").replace('$', "");
        let (a, b) = r.split_once(':').unwrap_or((&r, &r));
        match name {
            "_xlnm.Print_Area" => {
                if let (Some(a), Some(b)) = (crate::engine::parse_ref(a), crate::engine::parse_ref(b)) {
                    s.areas.push((a, b));
                } else if let Some((a, b)) = lines_of(a, b) {
                    // Whole rows or columns.
                    let whole = if a.0 { (Pos { row: a.1 + 1, col: 0 }, Pos { row: b + 1, col: MAX_COLS - 1 }) } else { (Pos { row: 1, col: a.1 }, Pos { row: crate::engine::MAX_ROWS, col: b }) };
                    s.areas.push(whole);
                }
            }
            "_xlnm.Print_Titles" => match lines_of(a, b) {
                Some(((true, a), b)) => s.each_rows = Some((a, b)),
                Some(((false, a), b)) => s.each_cols = Some((a, b)),
                None => {}
            },
            _ => {}
        }
    }
}

/// `2:4` or `A:C`: whether they are rows, and the first and last by index.
fn lines_of(a: &str, b: &str) -> Option<((bool, u32), u32)> {
    if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
        return Some(((true, a.checked_sub(1)?), b.checked_sub(1)?));
    }
    Some(((false, crate::engine::parse_col(a)?), crate::engine::parse_col(b)?))
}


/// The protection of the workbook: its sheets stay as many as they are.
pub fn read_book(root: &Node) -> Option<Guard> {
    let p = child(root, NS_MAIN, "workbookProtection").filter(|p| yes(p, "lockStructure", false))?;
    let strong = p.attributes().filter(|a| a.name().starts_with("workbook") && a.name() != "workbookPassword").map(|a| (a.name().to_string(), a.value().to_string())).collect();
    Some(Guard { hash: attr(&p, "workbookPassword").and_then(|h| u16::from_str_radix(h, 16).ok()).filter(|h| *h != 0), strong, ..Default::default() })
}

pub fn book(g: &Guard) -> String {
    let mut a: String = g.strong.iter().filter(|k| k.0.starts_with("workbook")).map(|(k, v)| format!(" {k}=\"{}\"", xml_escape(v))).collect();
    if let Some(h) = g.hash {
        a.push_str(&format!(" workbookPassword=\"{h:04X}\""));
    }
    format!("<workbookProtection{a} lockStructure=\"1\"/>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_above_a_page_are_read_and_written() {
        let b = read_band("&L&\"Arial,Bold\"&12Sales && more&R&P of &N&K01+000x&KFF0000y");
        assert_eq!(b[0], [Piece { what: What::Text("Sales & more".into()), look: Letters { b: true, size: Some(12.0), font: Some("Arial".into()), ..Default::default() } }]);
        assert_eq!(b[2].len(), 5);
        assert_eq!(b[2][4].look.color.as_deref(), Some("#ff0000"));
        assert_eq!(read_band("plain"), read_band("&Cplain"));
        assert_eq!(read_band(&band_code(&b))[0], b[0]);
        assert_eq!(read_band(&band_code(&b))[2].last(), b[2].last());
    }

    #[test]
    fn printed_areas_are_names() {
        let mut s = Setup::default();
        read_name(&mut s, "_xlnm.Print_Area", "'My, sheet'!$A$1:$C$9,'My, sheet'!$E:$F");
        read_name(&mut s, "_xlnm.Print_Titles", "Data!$A:$B,Data!$1:$3");
        assert_eq!((s.areas.len(), s.areas[0].1, s.areas[1].0.col), (2, Pos { row: 9, col: 2 }, 4));
        assert_eq!((s.each_cols, s.each_rows), (Some((0, 1)), Some((0, 2))));
    }
}
