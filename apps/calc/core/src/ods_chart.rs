//! Charts in .ods files, which LiteAura's writer leaves out: each is a small
//! document of its own (`Object N/content.xml`) shown by a frame over the cells.

use std::collections::{BTreeMap, BTreeSet};

use crate::engine::{parse_range, parse_ref, quote_sheet, ref_name, Pos};
use crate::workbook::{Drawn, NOWHERE, new_chart_id, xml_escape, Chart, Sheet, Workbook};

type Parts = BTreeMap<String, Vec<u8>>;

/// Sizes of cells without one of their own in the files this app writes, CSS pixels.
pub const COL: f32 = 110.0;
pub const ROW: f32 = 30.0;
const PER_INCH: f32 = 96.0;

const NS: &str = "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" xmlns:chart=\"urn:oasis:names:tc:opendocument:xmlns:chart:1.0\" xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\"";

fn width(s: &Sheet, c: u32) -> f32 {
    s.col_widths.get(&c.to_string()).map_or(COL, |w| *w as f32)
}

fn height(s: &Sheet, r: u32) -> f32 {
    s.row_heights.get(&r.to_string()).map_or(ROW, |h| *h as f32)
}

/// The columns or rows of a sheet one after the other: runs of so many of one size, then
/// `each` for all that come after.
#[derive(Debug, Clone, PartialEq)]
pub struct Lines {
    runs: Vec<(u32, f32)>,
    pub each: f32,
}

impl Lines {
    pub fn new(each: f32) -> Lines {
        Lines { runs: Vec::new(), each }
    }

    pub fn push(&mut self, times: u32, size: f32) {
        match self.runs.last_mut() {
            Some(l) if l.1 == size => l.0 = l.0.saturating_add(times),
            _ if times > 0 => self.runs.push((times, size)),
            _ => {}
        }
    }

    /// The sizes of columns, by their index; hidden ones have none.
    pub fn cols_of(s: &Sheet) -> BTreeMap<u32, f32> {
        let mut m: BTreeMap<u32, f32> = s.col_widths.iter().filter_map(|(k, v)| Some((k.parse().ok()?, *v as f32))).collect();
        m.extend(s.hidden_cols.iter().map(|c| (*c, 0.0)));
        m
    }

    /// The same for rows, those in `hidden` (from 1) without a height.
    pub fn rows_of(s: &Sheet, hidden: &BTreeSet<u32>) -> BTreeMap<u32, f32> {
        let mut m: BTreeMap<u32, f32> = s.own_heights.iter().filter(|h| *h.1 as f32 > ROW).filter_map(|(k, v)| Some((k.checked_sub(1)?, *v as f32))).collect();
        m.extend(s.row_heights.iter().filter_map(|(k, v)| Some((k.parse::<u32>().ok()?.checked_sub(1)?, *v as f32))));
        m.extend(hidden.iter().filter_map(|r| Some((r.checked_sub(1)?, 0.0))));
        m
    }

    /// These with some of another size.
    pub fn with(&self, own: &BTreeMap<u32, f32>) -> Lines {
        let mut out = Lines::new(self.each);
        let mut at = 0u32;
        for (times, size) in &self.runs {
            let end = at.saturating_add(*times);
            for (k, v) in own.range(at..end) {
                out.push(k - at, *size);
                out.push(1, *v);
                at = k + 1;
            }
            out.push(end - at, *size);
            at = end;
        }
        for (k, v) in own.range(at..) {
            out.push(k - at, self.each);
            out.push(1, *v);
            at = k + 1;
        }
        out
    }

    /// Where the one at `n` (from 0) begins.
    pub fn start(&self, n: u32) -> f32 {
        let (mut left, mut at) = (n, 0.0);
        for (times, size) in &self.runs {
            let k = left.min(*times);
            at += k as f32 * size;
            left -= k;
        }
        at + left as f32 * self.each
    }

    pub fn size(&self, n: u32) -> f32 {
        let mut end = 0u32;
        self.runs.iter().find(|r| { end = end.saturating_add(r.0); n < end }).map_or(self.each, |r| r.1)
    }

    /// The one a place falls in, and where in it.
    pub fn find(&self, at: f32) -> (u32, f32) {
        let (mut n, mut left) = (0u32, at.max(0.0));
        for (times, size) in &self.runs {
            let all = size * *times as f32;
            if left < all {
                let k = (left / size) as u32;
                return (n + k, left - k as f32 * size);
            }
            left -= all;
            n = n.saturating_add(*times);
        }
        let k = (left / self.each) as u32;
        (n.saturating_add(k), left - k as f32 * self.each)
    }
}

/// `Sheet.A1` as ODF writes addresses.
pub fn address(sheet: &str, p: Pos) -> String {
    format!("{}.{}", quote_sheet(sheet), ref_name(p))
}

/// Writes the workbook's charts into the parts of the .ods written for it.
pub fn write(parts: &mut Parts, wb: &Workbook) {
    if wb.sheets.iter().all(|s| s.charts.is_empty()) {
        return;
    }
    let text = |p: &Parts, n: &str| p.get(n).and_then(|b| String::from_utf8(b.clone()).ok());
    let (Some(mut content), Some(mut manifest)) = (text(parts, "content.xml"), text(parts, "META-INF/manifest.xml")) else { return };
    let (mut at, mut n) = (0, 0);
    let values = wb.evaluate();
    for (i, s) in wb.sheets.iter().enumerate() {
        let Some(p) = content[at..].find("<table:table ").map(|p| p + at) else { return };
        let Some(gt) = content[p..].find('>').map(|g| g + p + 1) else { return };
        at = gt;
        let mut shapes = String::new();
        // What the filter hides takes no place.
        let unseen = if s.charts.is_empty() { BTreeSet::new() } else { crate::workbook::unseen_rows(s, &values[i]) };
        for c in &s.charts {
            let block = parse_range(&c.range, s.rows);
            if block.is_none() && c.drawn.series.is_empty() {
                continue;
            }
            n += 1;
            while parts.contains_key(&format!("Object {n}/content.xml")) {
                n += 1;
            }
            let a = parse_ref(&c.anchor).unwrap_or(Pos { row: 2, col: 4 });
            let (x, y) = (Lines::new(COL).with(&Lines::cols_of(s)).start(a.col), Lines::new(ROW).with(&Lines::rows_of(s, &unseen)).start(a.row.max(1) - 1));
            let inch = |v: f32| format!("{:.4}in", v / PER_INCH);
            shapes.push_str(&format!(
                "<draw:frame draw:name=\"Chart {n}\" svg:x=\"{}\" svg:y=\"{}\" svg:width=\"{}\" svg:height=\"{}\"><draw:object draw:notify-on-update-of-ranges=\"{}\" xlink:href=\"./Object {n}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/></draw:frame>",
                inch(x), inch(y), inch(c.width as f32), inch(c.height as f32), block.map_or(String::new(), |(lo, hi)| xml_escape(&format!("{}:{}", address(c.on(&s.name), lo), ref_name(hi))))
            ));
            parts.insert(format!("Object {n}/content.xml"), chart_xml(&s.name, c, block, s.rows).into_bytes());
            manifest = manifest.replacen("</manifest:manifest>", &format!("<manifest:file-entry manifest:full-path=\"Object {n}/\" manifest:media-type=\"application/vnd.oasis.opendocument.chart\"/><manifest:file-entry manifest:full-path=\"Object {n}/content.xml\" manifest:media-type=\"text/xml\"/></manifest:manifest>"), 1);
        }
        if !shapes.is_empty() {
            // There may be other shapes over the sheet.
            const OPEN: &str = "<table:shapes>";
            let more = content[at..].starts_with(OPEN);
            at += if more { OPEN.len() } else { 0 };
            let xml = if more { shapes } else { format!("{OPEN}{shapes}</table:shapes>") };
            content.insert_str(at, &xml);
            at += xml.len();
        }
    }
    for (ns, uri) in [("draw", "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"), ("svg", "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"), ("xlink", "http://www.w3.org/1999/xlink")] {
        if !content.contains(&format!("xmlns:{ns}=")) {
            content = content.replacen("<office:document-content", &format!("<office:document-content xmlns:{ns}=\"{uri}\""), 1);
        }
    }
    parts.insert("content.xml".into(), content.into_bytes());
    parts.insert("META-INF/manifest.xml".into(), manifest.into_bytes());
}

/// The document of a chart on `sheet` that reads the cells `block`.
pub fn chart_xml(sheet: &str, c: &Chart, block: Option<(Pos, Pos)>, rows: u32) -> String {
    let look = c.laid(rows);
    let made = crate::chart::write_ods(sheet, c, &look);
    let labels = c.labels && block.is_some_and(|(lo, hi)| hi.col > lo.col);
    let class = match c.kind.as_str() {
        "line" => "chart:line",
        "area" => "chart:area",
        "pie" if look.hole => "chart:ring",
        "pie" => "chart:circle",
        "scatter" => "chart:scatter",
        "radar" => "chart:radar",
        _ => "chart:bar",
    };
    let has = match (c.header, labels) {
        (true, true) => "both",
        (true, false) => "row",
        (false, true) => "column",
        _ => "none",
    };
    let title = if c.title.is_empty() { String::new() } else { format!("<chart:title><text:p>{}</text:p></chart:title>", xml_escape(&c.title)) };
    let inch = |v: u32| format!("{:.4}in", v as f32 / PER_INCH);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-content {NS} office:version=\"1.2\"><office:automatic-styles><style:style style:name=\"plot\" style:family=\"chart\"><style:chart-properties chart:vertical=\"{}\" chart:auto-position=\"true\" chart:auto-size=\"true\"{}/></style:style><style:style style:name=\"axis\" style:family=\"chart\"><style:chart-properties chart:display-label=\"true\"/></style:style>{}</office:automatic-styles><office:body><office:chart><chart:chart chart:class=\"{class}\" svg:width=\"{}\" svg:height=\"{}\">{title}{}<chart:plot-area chart:style-name=\"plot\"{} chart:data-source-has-labels=\"{has}\">{}{}</chart:plot-area>{}</chart:chart></office:chart></office:body></office:document-content>",
        c.kind == "bar",
        if look.shares { " chart:percentage=\"true\"" } else if look.stacked { " chart:stacked=\"true\"" } else { "" },
        made.styles,
        inch(c.width),
        inch(c.height),
        if look.legend { format!("<chart:legend chart:legend-position=\"{}\"/>", match look.corner.as_str() { "t" => "top", "l" => "start", "r" => "end", _ => "bottom" }) } else { String::new() },
        block.map_or(String::new(), |(lo, hi)| format!(" table:cell-range-address=\"{}\"", xml_escape(&format!("{}:{}", address(c.on(sheet), lo), ref_name(hi))))),
        made.axes,
        made.lines,
        made.table,
    )
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let p = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    Some(&tag[p..p + tag[p..].find('"')?])
}

pub fn px(v: &str) -> Option<f32> {
    let cut = v.find(|c: char| c.is_ascii_alphabetic())?;
    let n: f32 = v[..cut].parse().ok()?;
    Some(n * match &v[cut..] {
        "in" => PER_INCH,
        "cm" => PER_INCH / 2.54,
        "mm" => PER_INCH / 25.4,
        "pt" => PER_INCH / 72.0,
        "px" => 1.0,
        _ => return None,
    })
}

/// `$Sheet1.$A$1:.$C$9` as its sheet and its cells, `A1:C9`.
pub(crate) fn plain_range(v: &str) -> Option<(String, String)> {
    // The first of several ranges; a quoted sheet name may hold spaces.
    let v = v.replace("&apos;", "'").replace("&#39;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
    let mut quoted = false;
    let v = v.trim().split(|c: char| {
        quoted ^= c == '\'';
        !quoted && c == ' '
    }).next()?;
    let cell = |s: &str| s.rsplit('.').next().map(|c| c.replace('$', "")).filter(|c| parse_ref(c).is_some());
    let mut quoted = false;
    let colon = v.char_indices().filter(|(_, c)| { quoted ^= *c == '\''; !quoted && *c == ':' }).last();
    let (a, b) = colon.map_or((v, v), |(p, _)| (&v[..p], &v[p + 1..]));
    let sheet = a.rsplit_once('.').map_or("", |s| s.0).trim_start_matches('$');
    let sheet = sheet.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).map_or_else(|| sheet.to_string(), |s| s.replace("''", "'"));
    Some((sheet, format!("{}:{}", cell(a)?, cell(b)?)))
}

/// The tag `<name ...>` at or after `from`.
fn tag<'a>(xml: &'a str, name: &str, from: usize) -> Option<(usize, &'a str)> {
    let p = from + xml.get(from..)?.find(&format!("<{name}"))?;
    Some((p, &xml[p..p + xml[p..].find('>')?]))
}

/// Reads the charts of an .ods into the workbook read from it. How many of its
/// embedded objects are not charts this app draws.
pub fn read(parts: &Parts, wb: &mut Workbook) -> usize {
    let text = |n: &str| parts.get(n).map(|b| String::from_utf8_lossy(b).into_owned());
    let Some(content) = text("content.xml") else { return 0 };
    let (mut at, mut other) = (0, 0);
    for s in &mut wb.sheets {
        let Some((p, _)) = tag(&content, "table:table ", at) else { break };
        let end = content[p..].find("</table:table>").map_or(content.len(), |e| p + e);
        at = end;
        let table = &content[p..end];
        let mut from = 0;
        let mut n = 0;
        while let Some((f, frame)) = tag(table, "draw:frame", from) {
            n += 1;
            let stop = table[f..].find("</draw:frame>").map_or(table.len(), |e| f + e);
            from = stop.max(f + 1);
            let Some((_, obj)) = tag(&table[..stop], "draw:object ", f) else { continue };
            let object = attr(obj, "xlink:href").map(|h| format!("{}/content.xml", h.trim_start_matches("./").trim_end_matches('/')));
            let Some(mut c) = object.and_then(|o| text(&o)).and_then(|x| chart_of(&x)) else {
                other += 1;
                continue;
            };
            let get = |n: &str| attr(frame, n).and_then(px);
            c.width = get("svg:width").unwrap_or(480.0) as u32;
            c.height = get("svg:height").unwrap_or(300.0) as u32;
            // In a cell: that cell; over the sheet: where its corner falls.
            let shapes = table.find("<table:shapes").is_some_and(|a| a < f && table[a..].find("</table:shapes>").is_none_or(|e| a + e > f));
            let (mut x, mut y) = (get("svg:x").unwrap_or(0.0) + 2.0, get("svg:y").unwrap_or(0.0) + 2.0);
            if !shapes {
                let rows = table[..f].matches("<table:table-row").count() as u32;
                let row = table[..f].rfind("<table:table-row").unwrap_or(0);
                let col = table[row..f].matches("<table:table-cell").count().saturating_sub(1) as u32;
                x += (0..col).map(|i| width(s, i)).sum::<f32>();
                y += (1..rows).map(|i| height(s, i)).sum::<f32>();
            }
            let (mut col, mut row) = (0, 1);
            while col + 1 < s.cols && x >= width(s, col) {
                x -= width(s, col);
                col += 1;
            }
            while row < s.rows && y >= height(s, row) {
                y -= height(s, row);
                row += 1;
            }
            c.anchor = ref_name(Pos { row, col });
            if c.source.eq_ignore_ascii_case(&s.name) {
                c.source.clear();
            } else if c.source == NOWHERE || c.source == "local-table" {
                c.source = NOWHERE.into();
                c.range.clear();
            }
            crate::workbook::sanitize_chart(&mut c);
            c.origin.at = n;
            if let Some(mut l) = c.drawn.look.take().map(std::sync::Arc::unwrap_or_clone) {
                for k in l.lines.iter_mut().flat_map(|l| [&mut l.name, &mut l.places, &mut l.numbers]).flatten().filter(|k| k.0.eq_ignore_ascii_case(&s.name)) {
                    k.0.clear();
                }
                c.set_look(l);
            }
            s.charts.push(c);
        }
    }
    other
}

/// The numbers a chart keeps in its own table: names in the first column and row.
fn drawn(xml: &str) -> Drawn {
    let mut out = Drawn::default();
    let Ok(doc) = roxmltree::Document::parse(xml) else { return out };
    let named = |n: &roxmltree::Node, w: &str| n.tag_name().name() == w;
    let Some(table) = doc.descendants().find(|n| named(n, "table")) else { return out };
    let text = |c: &roxmltree::Node| c.children().filter(|p| named(p, "p")).flat_map(|p| p.descendants().filter_map(|t| t.is_text().then(|| t.text().unwrap_or("").to_string())).collect::<Vec<_>>()).collect::<String>();
    let rows = |head: bool| table.descendants().filter(move |r| named(r, "table-row") && r.ancestors().any(|a| named(&a, "table-header-rows")) == head);
    for c in rows(true).next().iter().flat_map(|r| r.children()).filter(|c| named(c, "table-cell")).skip(1).take(24) {
        out.series.push((text(&c), Vec::new()));
    }
    for r in rows(false).take(500) {
        let mut cells = r.children().filter(|c| named(c, "table-cell"));
        out.names.push(cells.next().map(|c| text(&c)).unwrap_or_default());
        for (c, s) in cells.zip(&mut out.series) {
            s.1.push(c.attributes().find(|a| a.name() == "value").and_then(|a| a.value().parse::<f64>().ok()).filter(|n| n.is_finite()));
        }
    }
    // The numbers along a chart of points are columns of their own.
    let along: BTreeSet<usize> = doc.descendants().filter(|n| named(n, "domain")).filter_map(|n| n.attributes().find(|a| a.name() == "cell-range-address").and_then(|a| plain_range(a.value()))).filter(|r| r.0 == "local-table").filter_map(|r| (parse_range(&r.1, crate::engine::MAX_ROWS)?.0.col as usize).checked_sub(1)).filter(|c| *c < out.series.len()).collect();
    if let Some(c) = along.first() {
        out.names = out.series[*c].1.iter().map(|v| v.map_or(String::new(), |v| v.to_string())).collect();
    }
    for c in along.iter().rev() {
        out.series.remove(*c);
    }
    out
}

fn chart_of(xml: &str) -> Option<Chart> {
    let (_, chart) = tag(xml, "chart:chart ", 0)?;
    let (_, plot) = tag(xml, "chart:plot-area", 0)?;
    let vertical = xml.contains("chart:vertical=\"true\"");
    let kind = match attr(chart, "chart:class")?.rsplit(':').next()? {
        "bar" if vertical => "bar",
        "bar" => "column",
        "line" | "stock" => "line",
        "area" | "surface" => "area",
        "circle" | "ring" => "pie",
        "scatter" | "bubble" => "scatter",
        "radar" | "filled-radar" => "radar",
        _ => return None,
    };
    // The whole range, or the block its series and categories cover.
    let (source, range) = match attr(plot, "table:cell-range-address").and_then(plain_range) {
        Some(r) => r,
        None => {
            let mut b: Option<(Pos, Pos)> = None;
            let mut of: Option<String> = None;
            for key in ["chart:values-cell-range-address", "chart:label-cell-address", "table:cell-range-address"] {
                let mut from = 0;
                while let Some(p) = xml[from..].find(&format!(" {key}=\"")).map(|p| p + from) {
                    from = p + key.len() + 3;
                    let Some((on, r)) = xml[from..].split('"').next().and_then(plain_range) else { continue };
                    if *of.get_or_insert_with(|| on.clone()) != on {
                        continue;
                    }
                    if let Some((lo, hi)) = parse_range(&r, crate::engine::MAX_ROWS) {
                        let o = b.unwrap_or((lo, hi));
                        b = Some((Pos { row: o.0.row.min(lo.row), col: o.0.col.min(lo.col) }, Pos { row: o.1.row.max(hi.row), col: o.1.col.max(hi.col) }));
                    }
                }
            }
            let drawn = drawn(xml);
            match b {
                Some((lo, hi)) => (of.unwrap_or_default(), format!("{}:{}", ref_name(lo), ref_name(hi))),
                // Its numbers are its own.
                None if !drawn.series.is_empty() => (NOWHERE.into(), String::new()),
                None => return None,
            }
        }
    };
    let has = attr(plot, "chart:data-source-has-labels").unwrap_or("");
    // Its axes have titles too.
    let title = tag(&xml[..xml.find("<chart:plot-area").unwrap_or(xml.len())], "chart:title", 0).map(|(p, _)| {
        let end = xml[p..].find("</chart:title>").map_or(xml.len(), |e| p + e);
        let mut out = String::new();
        let mut skip = false;
        for ch in xml[p..end].chars() {
            match ch {
                '<' => skip = true,
                '>' => skip = false,
                c if !skip => out.push(c),
                _ => {}
            }
        }
        out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
    });
    Some(Chart {
        id: new_chart_id(),
        kind: kind.into(),
        range,
        source,
        drawn: Drawn { look: Some(std::sync::Arc::new(crate::chart::read_ods(xml))), ..drawn(xml) },
        title: title.unwrap_or_default(),
        header: matches!(has, "both" | "row") || (has.is_empty() && xml.contains("chart:label-cell-address")),
        labels: matches!(has, "both" | "column") || (has.is_empty() && xml.contains("<chart:categories")) || (kind == "scatter" && xml.contains("<chart:domain")),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_added_up_and_found() {
        let l = Lines::new(10.0).with(&[(2, 30.0), (3, 0.0)].into());
        assert_eq!((l.start(2), l.start(3), l.start(4), l.start(6)), (20.0, 50.0, 50.0, 70.0));
        assert_eq!((l.find(19.0), l.find(45.0), l.find(50.0), l.find(75.0)), ((1, 9.0), (2, 25.0), (4, 0.0), (6, 5.0)));
        assert_eq!((l.size(2), l.size(3), l.size(9)), (30.0, 0.0, 10.0));
        assert_eq!(l.with(&[(0, 5.0), (3, 7.0)].into()).start(5), 5.0 + 10.0 + 30.0 + 7.0 + 10.0);
    }

    #[test]
    fn charts_come_back() {
        let mut wb = Workbook::default();
        wb.sheets.push(Sheet::named("It's two"));
        wb.sheets[1].col_widths.insert("0".into(), 200);
        for (i, kind) in ["bar", "column", "pie"].iter().enumerate() {
            wb.sheets[1].charts.push(Chart { id: "x".into(), kind: kind.to_string(), range: "A1:C5".into(), title: "A & <b>".into(), anchor: format!("D{}", i * 10 + 3), header: i != 1, labels: i != 2, width: 400, height: 240, ..Default::default() });
        }
        let bytes = crate::ods_io::export(&wb).unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(&bytes[..])).unwrap();
        let mut parts = Parts::new();
        for i in 0..z.len() {
            let mut f = z.by_index(i).unwrap();
            let mut d = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut d).unwrap();
            parts.insert(f.name().to_string(), d);
        }
        write(&mut parts, &wb);
        assert!(roxmltree::Document::parse(std::str::from_utf8(&parts["content.xml"]).unwrap()).is_ok());
        assert!(roxmltree::Document::parse(std::str::from_utf8(&parts["Object 1/content.xml"]).unwrap()).is_ok());
        let mut back = wb.clone();
        back.sheets.iter_mut().for_each(|s| s.charts.clear());
        assert_eq!(read(&parts, &mut back), 0);
        for c in back.sheets[1].charts.iter_mut() {
            c.id = "x".into();
        }
        assert_eq!(back, wb);
        // Excel names the folder of an object with a slash after it.
        let slashed = String::from_utf8(parts["content.xml"].clone()).unwrap().replace("xlink:href=\"./Object 1\"", "xlink:href=\"Object 1/\"");
        assert!(slashed.contains("Object 1/\""));
        parts.insert("content.xml".into(), slashed.into_bytes());
        back.sheets.iter_mut().for_each(|s| s.charts.clear());
        assert_eq!((read(&parts, &mut back), back.sheets[1].charts.len()), (0, 3));
    }

    #[test]
    fn ranges_as_libreoffice_writes_them() {
        assert_eq!(plain_range("$Sheet1.$A$1:.$C$9"), Some(("Sheet1".into(), "A1:C9".into())));
        assert_eq!(plain_range("'My tab'.B2:'My tab'.B9"), Some(("My tab".into(), "B2:B9".into())));
        assert_eq!(plain_range("local-table.A1"), Some(("local-table".into(), "A1:A1".into())));
    }
}
