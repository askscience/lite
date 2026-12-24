//! What formulas read in other files: the values a workbook keeps of them.
//!
//! An `.xlsx` numbers the files it reads and says `[1]Sheet1!A1`; an `.ods` writes where the
//! file is, which is `'file:///home/[a.ods]Sheet1'!A1` here. Neither is ever opened: the
//! formulas are worked out with what the file remembers.

use std::collections::BTreeMap;

use roxmltree::{Document, Node};

use crate::engine::{self, col_name, formula_pieces, join_pieces, parse_ref, ref_name, Piece, Pos, Value};
use crate::ods_io::{NS_OFFICE, NS_TABLE};
use crate::workbook::{xml_escape, Workbook};

/// Most cells kept of other files, and most files.
const MAX_CELLS: usize = 200_000;
const MAX_FILES: usize = 1000;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outside {
    /// Where the files are that formulas know by number, the first is 1.
    pub links: Vec<String>,
    pub sheets: Vec<Far>,
}

/// A sheet of another file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Far {
    /// As formulas say it: `[1]Sheet1`, `file:///home/[a.ods]Sheet1`.
    pub name: String,
    pub cells: BTreeMap<String, String>,
}

impl Outside {
    fn room(&self) -> usize {
        MAX_CELLS.saturating_sub(self.sheets.iter().map(|s| s.cells.len()).sum())
    }

    /// One `externalLink` part, whose file is at `target`.
    pub fn read_xlsx(&mut self, xml: Option<&str>, target: &str) {
        self.links.push(target.to_string());
        let n = self.links.len();
        let Some(doc) = xml.filter(|_| n <= MAX_FILES).and_then(|x| Document::parse(x).ok()) else { return };
        let of = |n: &Node, k: &str| n.attribute(k).map(str::to_string);
        let is = |n: &Node, k: &str| n.is_element() && n.tag_name().name() == k;
        let names: Vec<String> = doc.descendants().filter(|n| is(n, "sheetName")).filter_map(|n| of(&n, "val")).collect();
        for d in doc.descendants().filter(|n| is(n, "sheetData")) {
            let Some(name) = of(&d, "sheetId").and_then(|i| names.get(i.parse::<usize>().ok()?)) else { continue };
            let mut far = Far { name: format!("[{n}]{name}"), ..Default::default() };
            let room = self.room();
            for c in d.descendants().filter(|n| is(n, "cell")).take(room) {
                let v = c.children().find(|n| is(n, "v")).and_then(|v| v.text()).unwrap_or("");
                let Some(p) = c.attribute("r").and_then(parse_ref) else { continue };
                let v = match c.attribute("t") {
                    Some("str") => crate::xlsx::text_cell(v),
                    Some("b") => if v.trim() == "1" { "TRUE" } else { "FALSE" }.into(),
                    _ => v.trim().to_string(),
                };
                if !v.is_empty() {
                    far.cells.insert(ref_name(p), v);
                }
            }
            self.sheets.push(far);
        }
    }

    /// A table of an `.ods` that holds what was last read of a sheet in another file.
    pub fn read_ods(&mut self, table: &Node, value: impl Fn(&Node) -> Option<String>) {
        let Some(name) = table.attribute((NS_TABLE, "name")).and_then(|n| crate::ods_io::split_ref_part(&format!("{n}.A1")).0) else { return };
        if self.sheets.len() >= MAX_FILES {
            return;
        }
        let mut far = Far { name, ..Default::default() };
        let mut room = self.room();
        let times = |n: &Node, k: &str| n.attribute((NS_TABLE, k)).and_then(|v| v.parse::<u32>().ok()).unwrap_or(1).max(1);
        let mut row = 1u32;
        for r in table.descendants().filter(|n| n.has_tag_name((NS_TABLE, "table-row"))) {
            let rows = times(&r, "number-rows-repeated");
            let mut col = 0u32;
            for c in r.children().filter(|n| n.has_tag_name((NS_TABLE, "table-cell"))) {
                let cols = times(&c, "number-columns-repeated");
                if c.has_attribute((NS_OFFICE, "value-type")) {
                    if let Some(v) = value(&c) {
                        for (y, x) in (0..rows.min(engine::MAX_ROWS)).flat_map(|y| (0..cols.min(engine::MAX_COLS)).map(move |x| (y, x))) {
                            let p = Pos { row: row.saturating_add(y), col: col.saturating_add(x) };
                            if room == 0 || p.row > engine::MAX_ROWS || p.col >= engine::MAX_COLS {
                                break;
                            }
                            room -= 1;
                            far.cells.insert(ref_name(p), v.clone());
                        }
                    }
                }
                col = col.saturating_add(cols);
            }
            row = row.saturating_add(rows);
        }
        self.sheets.push(far);
    }

    /// The file a sheet is of and its own name.
    fn parts(&self, name: &str) -> Option<(String, String)> {
        let (dir, rest) = name.split_once('[')?;
        let (file, sheet) = rest.split_once(']')?;
        match file.parse::<usize>() {
            Ok(n) if dir.is_empty() => Some((self.links.get(n.checked_sub(1)?)?.clone(), sheet.into())),
            _ => Some((format!("{dir}{file}"), sheet.into())),
        }
    }
}

/// The workbook with the other files its formulas read named as `.ods` files or `.xlsx`
/// files do; `None` when it reads none.
pub fn spoken(wb: &Workbook, ods: bool) -> Option<Workbook> {
    let uses = |f: &str| f.contains('[') && f.contains('!');
    let reads = |s: &crate::workbook::Sheet| s.cells.values().any(|v| v.starts_with('=') && uses(v));
    if wb.outside == Outside::default() && !wb.sheets.iter().any(reads) && !wb.names.iter().any(|n| uses(&n.body)) {
        return None;
    }
    let mut out = wb.clone();
    let mut links: Vec<String> = Vec::new();
    let mut said = |name: &str| -> Option<String> {
        let (file, sheet) = wb.outside.parts(name)?;
        if ods {
            let (dir, file) = file.split_at(file.rfind('/').map_or(0, |i| i + 1));
            return Some(format!("{dir}[{file}]{sheet}"));
        }
        let n = links.iter().position(|l| *l == file).unwrap_or_else(|| {
            links.push(file);
            links.len() - 1
        });
        Some(format!("[{}]{sheet}", n + 1))
    };
    let mut told = |f: &mut String| {
        if !uses(f) {
            return;
        }
        let list: Vec<Piece> = formula_pieces(f)
            .into_iter()
            .map(|p| match p {
                Piece::Ref { sheet: Some(s), word } => Piece::Ref { sheet: Some(said(&s).unwrap_or(s)), word },
                Piece::Name { sheet, word } => Piece::Name { sheet: said(&sheet).unwrap_or(sheet), word },
                p => p,
            })
            .collect();
        *f = join_pieces(&list);
    };
    for s in &mut out.sheets {
        s.cells.values_mut().filter(|v| v.starts_with('=')).for_each(&mut told);
        s.kept.0.values_mut().for_each(|k| told(&mut k.raw));
        s.arrays.0.values_mut().for_each(|a| a.raw.iter_mut().for_each(&mut told));
    }
    out.names.iter_mut().for_each(|n| told(&mut n.body));
    for f in &mut out.outside.sheets {
        f.name = said(&f.name).unwrap_or_else(|| f.name.clone());
    }
    out.outside.links = links;
    Some(out)
}

/// Its cells by row, each with its column.
fn rows(far: &Far) -> BTreeMap<u32, BTreeMap<u32, &str>> {
    let mut out: BTreeMap<u32, BTreeMap<u32, &str>> = BTreeMap::new();
    for (k, v) in &far.cells {
        if let Some(p) = parse_ref(k) {
            out.entry(p.row).or_default().insert(p.col, v);
        }
    }
    out
}

/// The `externalLink` parts, one a file: what is in it and where the file is.
pub fn write_xlsx(o: &Outside) -> Vec<(String, String)> {
    o.links
        .iter()
        .enumerate()
        .map(|(i, link)| {
            let start = format!("[{}]", i + 1);
            let mine: Vec<(&Far, &str)> = o.sheets.iter().filter_map(|f| Some((f, f.name.strip_prefix(&start)?))).collect();
            let names: String = mine.iter().map(|(_, n)| format!("<sheetName val=\"{}\"/>", xml_escape(n))).collect();
            let mut data = String::new();
            for (id, (f, _)) in mine.iter().enumerate() {
                data.push_str(&format!("<sheetData sheetId=\"{id}\">"));
                for (r, cells) in rows(f) {
                    data.push_str(&format!("<row r=\"{r}\">"));
                    for (c, raw) in cells {
                        let (t, v) = match engine::parse_value(raw) {
                            Value::Number(n) => ("", engine::format_number(n)),
                            Value::Bool(b) => (" t=\"b\"", u8::from(b).to_string()),
                            Value::Error(k) => (" t=\"e\"", k.code().to_string()),
                            v => (" t=\"str\"", xml_escape(&v.to_text())),
                        };
                        data.push_str(&format!("<cell r=\"{}{r}\"{t}><v>{v}</v></cell>", col_name(c)));
                    }
                    data.push_str("</row>");
                }
                data.push_str("</sheetData>");
            }
            let body = if mine.is_empty() { String::new() } else { format!("<sheetNames>{names}</sheetNames><sheetDataSet>{data}</sheetDataSet>") };
            let part = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<externalLink xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><externalBook xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" r:id=\"rId1\">{body}</externalBook></externalLink>");
            (part, link.clone())
        })
        .collect()
}

/// The tables of an `.ods` that hold what is known of other files.
pub fn write_ods(o: &Outside) -> String {
    let mut out = String::new();
    for f in &o.sheets {
        let Some((file, sheet)) = o.parts(&f.name) else { continue };
        let name = format!("'{}'#{sheet}", file.replace('\'', "''"));
        out.push_str(&format!("<table:table table:name=\"{}\" table:print=\"false\"><table:table-source xlink:type=\"simple\" xlink:href=\"{}\" table:table-name=\"{}\" table:mode=\"copy-results-only\"/><table:table-column/>", xml_escape(&name), xml_escape(&file), xml_escape(&sheet)));
        let mut at = 1;
        let skip = |n: u32, what: &str, times: &str, inner: &str| if n == 0 { String::new() } else { format!("<table:{what} table:{times}=\"{n}\"{}", if inner.is_empty() { "/>".into() } else { format!(">{inner}</table:{what}>") }) };
        for (r, cells) in rows(f) {
            out.push_str(&skip(r - at, "table-row", "number-rows-repeated", "<table:table-cell/>"));
            out.push_str("<table:table-row>");
            let mut col = 0;
            for (c, raw) in cells {
                out.push_str(&skip(c - col, "table-cell", "number-columns-repeated", ""));
                out.push_str(&match engine::parse_value(raw) {
                    Value::Number(n) => format!("<table:table-cell office:value-type=\"float\" office:value=\"{}\"/>", engine::format_number(n)),
                    Value::Bool(b) => format!("<table:table-cell office:value-type=\"boolean\" office:boolean-value=\"{b}\"/>"),
                    v => format!("<table:table-cell office:value-type=\"string\"><text:p>{}</text:p></table:table-cell>", xml_escape(&v.to_text())),
                });
                col = c + 1;
            }
            out.push_str("</table:table-row>");
            at = r + 1;
        }
        if f.cells.is_empty() {
            out.push_str("<table:table-row><table:table-cell/></table:table-row>");
        }
        out.push_str("</table:table>");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbook::Sheet;

    #[test]
    fn formulas_read_what_is_known_of_other_files() {
        let far = |name: &str| Far { name: name.into(), cells: [("A1", "2"), ("A2", "3"), ("B2", "pear"), ("C4", "TRUE")].map(|(k, v)| (k.to_string(), v.to_string())).into() };
        let cells = [("A1", "=[1]Prices!A1*2"), ("A2", "=SUM('[1]Prices'!$A$1:$A$9)"), ("A3", "=VLOOKUP(3,[1]Prices!A:B,2,0)"), ("A4", "=[2]Gone!A1")];
        let s = Sheet { name: "Own".into(), cells: cells.map(|(k, v)| (k.to_string(), v.to_string())).into_iter().collect(), ..Default::default() };
        let wb = Workbook { sheets: vec![s], outside: Outside { links: vec!["file:///srv/it's/prices.xlsx".into(), "b.xlsx".into()], sheets: vec![far("[1]Prices")] }, ..Default::default() };
        let seen = |w: &Workbook| {
            let v = w.evaluate();
            assert_eq!(v.len(), 1);
            ["A1", "A2", "A3", "A4"].map(|k| v[0][k].to_text())
        };
        let want = ["4", "5", "pear", "#REF!"].map(String::from);
        assert_eq!(seen(&wb), want);
        let ods = crate::ods_io::import(&crate::ods_io::export(&wb).unwrap()).unwrap();
        assert_eq!(seen(&ods), want);
        assert_eq!(ods.sheets[0].cells["A1"], "='file:///srv/it''s/[prices.xlsx]Prices'!A1*2");
        let back = crate::xlsx::import(&crate::xlsx::export(&ods).unwrap()).unwrap();
        assert_eq!(seen(&back), want);
        assert_eq!(back.sheets[0].cells["A1"], "='[1]Prices'!A1*2");
        assert_eq!(back.outside.links, wb.outside.links);
        assert_eq!(back.outside.sheets[0], wb.outside.sheets[0]);
    }
}
