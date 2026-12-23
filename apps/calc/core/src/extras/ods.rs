//! Notes, links and checks in `.ods` files: notes and links are in the cells, checks are a
//! list that cells name.

use std::collections::HashMap;

use roxmltree::Node;

use super::{short, Alert, Check, Extras, Kind, Link, Note, What};
use crate::engine::{self, quote_sheet, ref_name, Pos};
use crate::ods_io::{from_openformula, spaced, split_ref_part, to_openformula, NS_OFFICE, NS_TABLE, NS_TEXT};
use crate::rules::ods::{split, COMPARE};
use crate::rules::{corner, Is};
use crate::workbook::{split_sheet, xml_escape};

const NS_DC: &str = "http://purl.org/dc/elements/1.1/";
const NS_XLINK: &str = "http://www.w3.org/1999/xlink";
const KINDS: [(&str, Kind); 5] = [("whole-number", Kind::Whole), ("decimal-number", Kind::Decimal), ("date", Kind::Date), ("time", Kind::Time), ("text-length", Kind::Length)];

fn paras(n: &Node) -> String {
    n.children().filter(|c| c.has_tag_name((NS_TEXT, "p"))).map(|p| crate::ods_io::para(&p)).collect::<Vec<_>>().join("\n")
}

/// The checks of a file by their names.
pub fn read_checks(spreadsheet: &Node) -> HashMap<String, Check> {
    let list = spreadsheet.children().find(|n| n.has_tag_name((NS_TABLE, "content-validations")));
    list.iter().flat_map(|l| l.children()).filter(|n| n.has_tag_name((NS_TABLE, "content-validation"))).filter_map(|n| Some((n.attribute((NS_TABLE, "name"))?.to_string(), read_check(&n)))).collect()
}

fn read_check(n: &Node) -> Check {
    let get = |name: &str| n.attribute((NS_TABLE, name));
    let part = |name: &str| n.children().find(|c| c.has_tag_name((NS_TABLE, name)));
    let shows = |p: &Option<Node>| p.as_ref().is_some_and(|p| p.attribute((NS_TABLE, "display")) != Some("false"));
    let said = |p: &Option<Node>| p.as_ref().map(|p| (p.attribute((NS_TABLE, "title")).unwrap_or("").to_string(), paras(p))).unwrap_or_default();
    let (hint, error) = (part("help-message"), part("error-message"));
    Check {
        ranges: Vec::new(),
        base: get("base-cell-address").and_then(|a| engine::parse_ref(&split_ref_part(a).1.replace('$', ""))).unwrap_or(Pos { row: 1, col: 0 }),
        what: get("condition").and_then(read_what).unwrap_or(What::Any),
        blank: get("allow-empty-cell") != Some("false"),
        arrow: !matches!(get("display-list"), Some("no" | "none")),
        alert: shows(&error).then(|| match error.as_ref().and_then(|e| e.attribute((NS_TABLE, "message-type"))) {
            Some("warning") => Alert::Warning,
            Some("information") => Alert::Info,
            _ => Alert::Stop,
        }),
        error: said(&error),
        hint: if shows(&hint) { said(&hint) } else { Default::default() },
    }
}

/// `of:cell-content-is-whole-number() and cell-content()>5`.
fn read_what(s: &str) -> Option<What> {
    let s = s.trim();
    let s = s.strip_prefix("of:").or_else(|| s.strip_prefix("oooc:")).unwrap_or(s);
    let formula = |f: &str| from_openformula(&format!("={}", f.trim()));
    let inside = |s: &str| s.split_once('(').and_then(|x| x.1.rsplit_once(')')).map(|x| x.0.to_string());
    // Arguments are apart by commas there; older files have semicolons.
    let args = |s: &str| {
        let l = split(s, ';');
        if l.len() > 1 { l } else { split(s, ',') }
    };
    if s.starts_with("cell-content-is-in-list") {
        let l = args(&inside(s)?);
        let word = |w: &String| w.trim().strip_prefix('"').and_then(|w| w.strip_suffix('"')).map(|w| w.replace("\"\"", "\""));
        return match l.iter().map(word).collect::<Option<Vec<_>>>() {
            Some(l) => Some(What::List(l)),
            // One formula, or plain numbers.
            None if l.len() == 1 => Some(What::From(formula(&l[0]))),
            None => Some(What::List(l.iter().map(|w| word(w).unwrap_or_else(|| w.trim().to_string())).collect())),
        };
    }
    if s.starts_with("is-true-formula") {
        return Some(What::Formula(formula(&inside(s)?)));
    }
    let (first, rest) = s.split_once(" and ").unwrap_or(("", s));
    let kind = if rest.starts_with("cell-content-text-length") { Kind::Length } else { KINDS.iter().find(|k| first.contains(k.0)).map_or(Kind::Decimal, |k| k.1) };
    let rest = rest.trim();
    if rest.contains("is-between") || rest.contains("is-not-between") {
        let l: Vec<String> = args(&inside(rest)?).iter().map(|f| formula(f)).collect();
        return (l.len() == 2).then_some(What::Number(kind, if rest.contains("is-not-between") { Is::Outside } else { Is::Between }, l));
    }
    let with = rest.strip_prefix("cell-content-text-length()").or_else(|| rest.strip_prefix("cell-content()"))?.trim();
    let (op, is) = COMPARE.iter().find(|c| with.starts_with(c.0))?;
    Some(What::Number(kind, *is, vec![formula(&with[op.len()..])]))
}

/// The cells of each check, as few ranges as they are.
#[derive(Default)]
pub struct Checked<'a>(Vec<(&'a str, Vec<(Pos, Pos)>)>);

impl<'a> Checked<'a> {
    pub fn add(&mut self, name: &'a str, a: Pos, b: Pos) {
        let i = self.0.iter().position(|m| m.0 == name).unwrap_or_else(|| {
            self.0.push((name, Vec::new()));
            self.0.len() - 1
        });
        let list = &mut self.0[i].1;
        // Beside the last one, or under one of the last ones.
        if let Some(l) = list.last_mut().filter(|l| (l.0.row, l.1.row, l.1.col + 1) == (a.row, b.row, a.col)) {
            l.1.col = b.col;
        } else {
            list.push((a, b));
        }
    }

    pub fn list(self, checks: &HashMap<String, Check>) -> Vec<Check> {
        let mut out = Vec::new();
        for (name, cells) in self.0 {
            let Some(c) = checks.get(name) else { continue };
            // Rows alike one under the other.
            let mut ranges: Vec<(Pos, Pos)> = Vec::new();
            for (a, b) in cells {
                match ranges.iter_mut().rev().take(64).find(|r| (r.0.col, r.1.col, r.1.row + 1) == (a.col, b.col, a.row)) {
                    Some(r) => r.1.row = b.row,
                    None => ranges.push((a, b)),
                }
            }
            out.push(Check { ranges, ..c.clone() });
        }
        out
    }
}

/// The note and the link in a cell.
pub fn read_cell(cell: &Node, p: Pos, out: &mut Extras) {
    if let Some(a) = cell.children().find(|n| n.has_tag_name((NS_OFFICE, "annotation"))) {
        let of = |name: &str| a.children().find(|n| n.has_tag_name((NS_DC, name))).and_then(|n| n.text()).unwrap_or("").to_string();
        out.notes.insert(ref_name(p), Note { author: of("creator"), date: of("date"), text: short(&paras(&a)), shown: a.attribute((NS_OFFICE, "display")) == Some("true") });
    }
    let link = cell.children().filter(|n| n.has_tag_name((NS_TEXT, "p"))).flat_map(|n| n.descendants()).find(|n| n.has_tag_name((NS_TEXT, "a")));
    if let Some(to) = link.and_then(|l| l.attribute((NS_XLINK, "href"))).filter(|h| !h.is_empty()) {
        let target = match to.strip_prefix('#') {
            Some(place) if place.contains('.') && !place.contains('!') => {
                let f = from_openformula(&format!("=[{}]", if place.starts_with(['$', '\'']) || !place.contains(' ') { place.to_string() } else { place.rsplit_once('.').map_or(place.into(), |(s, c)| format!("{}.{c}", quote_sheet(s))) }));
                format!("#{}", &f[1..])
            }
            // From inside the package, where the folder of the file is one up.
            _ => to.strip_prefix("../").unwrap_or(to).to_string(),
        };
        out.links.push(Link { from: p, to: p, target, tip: String::new() });
    }
}

pub fn note_xml(n: &Note) -> String {
    let shown = if n.shown { " office:display=\"true\"" } else { "" };
    let part = |name: &str, v: &str| if v.is_empty() { String::new() } else { format!("<dc:{name}>{}</dc:{name}>", xml_escape(v)) };
    let text: String = n.text.split('\n').map(|l| format!("<text:p>{}</text:p>", spaced(l))).collect();
    format!("<office:annotation{shown}>{}{}{text}</office:annotation>", part("creator", &n.author), part("date", &n.date))
}

/// Whether a link is told from where the file is: `report.pdf`, `../data/a.ods`.
fn near(target: &str) -> bool {
    let scheme = target.split_once(':').is_some_and(|(s, _)| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')));
    !scheme && !target.is_empty() && !target.starts_with(['/', '\\'])
}

/// The paragraphs of a cell as a link.
pub fn linked(paras: &str, l: &Link) -> String {
    let href = match l.target.strip_prefix('#') {
        // A place, or a name.
        Some(p) => match split_sheet(p) {
            (Some(s), r) => format!("#{}.{r}", quote_sheet(&s)),
            _ => l.target.clone(),
        },
        None if near(&l.target) => format!("../{}", l.target),
        None => l.target.clone(),
    };
    let open = format!("<text:a xlink:type=\"simple\" xlink:href=\"{}\">", xml_escape(&href));
    if paras.is_empty() {
        return format!("<text:p>{open}</text:a></text:p>");
    }
    paras.replace("<text:p>", &format!("<text:p>{open}")).replace("</text:p>", "</text:a></text:p>")
}

/// A check as the list has it.
pub fn check_xml(c: &Check, name: &str, sheet: &str) -> String {
    let f = |f: &str| {
        let f = to_openformula(f);
        f.strip_prefix("of:=").unwrap_or(&f).to_string()
    };
    let c = Check { base: if c.ranges.is_empty() { c.base } else { corner(&c.ranges) }, ..c.cornered() };
    let mut condition = match &c.what {
        What::Any => String::new(),
        What::List(l) => format!("cell-content-is-in-list({})", l.iter().map(|i| format!("\"{}\"", i.replace('"', "\"\""))).collect::<Vec<_>>().join(";")),
        What::From(x) => format!("cell-content-is-in-list({})", f(x)),
        What::Formula(x) => format!("is-true-formula({})", f(x)),
        What::Number(k, is, l) => {
            let content = if *k == Kind::Length { "cell-content-text-length" } else { "cell-content" };
            let test = match is {
                Is::Between | Is::Outside => format!("{content}-is{}-between({})", if *is == Is::Between { "" } else { "-not" }, l.iter().map(|x| f(x)).collect::<Vec<_>>().join(",")),
                _ => format!("{content}(){}{}", COMPARE.iter().find(|x| x.1 == *is).map_or("=", |x| x.0), l.first().map(|x| f(x)).unwrap_or_default()),
            };
            match k {
                Kind::Length => test,
                _ => format!("cell-content-is-{}() and {test}", KINDS.iter().find(|x| x.1 == *k).map_or("decimal-number", |x| x.0)),
            }
        }
    };
    if !condition.is_empty() {
        condition = format!(" table:condition=\"{}\"", xml_escape(&format!("of:{condition}")));
    }
    let text = |t: &str| if t.is_empty() { String::new() } else { t.split('\n').map(|l| format!("<text:p>{}</text:p>", spaced(l))).collect() };
    let title = |t: &str| if t.is_empty() { String::new() } else { format!(" table:title=\"{}\"", xml_escape(t)) };
    let hint = if c.hint == Default::default() { String::new() } else { format!("<table:help-message{} table:display=\"true\">{}</table:help-message>", title(&c.hint.0), text(&c.hint.1)) };
    let kind = match c.alert {
        Some(Alert::Warning) => "warning",
        Some(Alert::Info) => "information",
        _ => "stop",
    };
    format!(
        "<table:content-validation table:name=\"{name}\"{condition} table:allow-empty-cell=\"{}\" table:display-list=\"{}\" table:base-cell-address=\"{}\">{hint}<table:error-message{} table:message-type=\"{kind}\" table:display=\"{}\">{}</table:error-message></table:content-validation>",
        c.blank,
        if c.arrow { "unsorted" } else { "no" },
        xml_escape(&format!("{}.{}", quote_sheet(sheet), ref_name(c.base))),
        title(&c.error.0),
        c.alert.is_some(),
        text(&c.error.1)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extras::tests::sample;

    #[test]
    fn links_to_files_beside_it() {
        for (target, href) in [("a b.pdf", "../a b.pdf"), ("../up/a.ods", "../../up/a.ods"), ("https://example.org/a", "https://example.org/a"), ("file:///tmp/a", "file:///tmp/a"), ("/tmp/a", "/tmp/a")] {
            let l = Link { from: Pos { row: 1, col: 0 }, to: Pos { row: 1, col: 0 }, target: target.into(), tip: String::new() };
            let x = linked("<text:p>x</text:p>", &l);
            assert!(x.contains(&format!("\"{href}\"")), "{x}");
        }
    }

    #[test]
    fn extras_stay_in_a_file() {
        let wb = sample();
        let back = crate::ods_io::import(&crate::ods_io::export(&wb).unwrap()).unwrap();
        let (a, mut b) = (&wb.sheets[0].extras, back.sheets[0].extras.clone());
        // There is no place for what is said of a link.
        assert_eq!(b.links[0].target, a.links[0].target);
        b.links[0].tip.clone_from(&a.links[0].tip);
        b.checks.sort_by_key(|c| a.checks.iter().position(|o| o.ranges == c.ranges));
        assert_eq!(b, *a);
        let xlsx = crate::xlsx::import(&crate::xlsx::export(&back).unwrap()).unwrap();
        assert_eq!(xlsx.sheets[0].extras.checks.len(), a.checks.len());
    }

    #[test]
    fn conditions_are_read_in_every_way_they_are_written() {
        let f = |s: &str| read_what(s).unwrap();
        assert_eq!(f("of:cell-content-is-in-list(\"a;b\";\"c\")"), What::List(vec!["a;b".into(), "c".into()]));
        assert_eq!(f("of:cell-content-is-in-list([$Lists.A1:.A3])"), What::From("=Lists!A1:A3".into()));
        assert_eq!(f("of:cell-content-is-whole-number() and cell-content()>=5"), What::Number(Kind::Whole, Is::AtLeast, vec!["=5".into()]));
        assert_eq!(f("cell-content-is-date() and cell-content-is-not-between(1;2)"), What::Number(Kind::Date, Is::Outside, vec!["=1".into(), "=2".into()]));
        assert_eq!(f("of:cell-content-text-length-is-between(1,[.A1])"), What::Number(Kind::Length, Is::Between, vec!["=1".into(), "=A1".into()]));
        assert_eq!(f("of:is-true-formula([.A1]>2)"), What::Formula("=A1>2".into()));
    }
}
