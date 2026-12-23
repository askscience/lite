//! Notes, links and checks in `.xlsx` files: notes are parts of their own, with a drawing
//! older programs show them by; links to other places are among the sheet's relations.

use std::collections::BTreeMap;

use roxmltree::{Document, Node};

use super::{short, Alert, Check, Extras, Kind, Link, Note, What};
use crate::engine::{parse_range, parse_ref, ref_name, Pos, MAX_ROWS};
use crate::rules::{corner, Is};
use crate::workbook::xml_escape;
use crate::xlsx::{all_text, attr, child, children, formula_in, formula_out, unescaped, NS_MAIN};

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_R: &str = REL;
const NS_X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const NS_XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";
const NS_TALK: &str = "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";
const COMPARE: [(&str, Is); 8] = [("between", Is::Between), ("notBetween", Is::Outside), ("equal", Is::Equal), ("notEqual", Is::Other), ("lessThan", Is::Less), ("greaterThan", Is::More), ("lessThanOrEqual", Is::AtMost), ("greaterThanOrEqual", Is::AtLeast)];
const KINDS: [(&str, Kind); 5] = [("whole", Kind::Whole), ("decimal", Kind::Decimal), ("date", Kind::Date), ("time", Kind::Time), ("textLength", Kind::Length)];

/// A relation of a part: its id, the end of its type, where it leads, whether that is
/// outside of the file.
pub struct Rel {
    pub id: String,
    pub kind: String,
    pub target: String,
    pub outside: bool,
}

pub fn read_rels(text: &str) -> Vec<Rel> {
    let Ok(doc) = Document::parse(text) else { return Vec::new() };
    doc.root_element()
        .children()
        .filter(|n| n.has_tag_name("Relationship") || n.tag_name().name() == "Relationship")
        .filter_map(|n| Some(Rel { id: attr(&n, "Id")?.into(), kind: attr(&n, "Type")?.rsplit('/').next()?.into(), target: attr(&n, "Target")?.into(), outside: attr(&n, "TargetMode") == Some("External") }))
        .collect()
}

fn yes(n: &Node, name: &str, or: bool) -> bool {
    attr(n, name).map_or(or, |v| v == "1" || v == "true" || v == "on")
}

fn ranges(s: &str) -> Vec<(Pos, Pos)> {
    s.split_whitespace().filter_map(|r| parse_range(r, MAX_ROWS)).collect()
}

/// `part`: the text of a part named as in the relations of the sheet; `people`: those who
/// write in talks, by their id.
pub fn read(root: &Node, rels: &[Rel], part: &mut dyn FnMut(&str) -> Option<String>, people: &BTreeMap<String, String>) -> Extras {
    let mut out = Extras::default();
    for l in child(root, NS_MAIN, "hyperlinks").iter().flat_map(|l| children(l, NS_MAIN, "hyperlink")) {
        let Some((from, to)) = attr(&l, "ref").and_then(|r| parse_range(r, MAX_ROWS)) else { continue };
        let place = attr(&l, "location").filter(|p| !p.is_empty());
        let far = l.attribute((NS_R, "id")).and_then(|id| rels.iter().find(|r| r.id == id)).map(|r| r.target.as_str());
        let target = match (far, place) {
            (Some(f), Some(p)) if !f.contains('#') => format!("{f}#{p}"),
            (Some(f), _) => f.to_string(),
            (None, Some(p)) => format!("#{}", p.trim_start_matches('#')),
            (None, None) => continue,
        };
        out.links.push(Link { from, to, target, tip: attr(&l, "tooltip").unwrap_or("").into() });
    }
    // Which notes always show is only in their drawing, which is not always XML.
    let mut shown: Vec<Pos> = Vec::new();
    for r in rels.iter().filter(|r| r.kind == "vmlDrawing") {
        for shape in part(&r.target).unwrap_or_default().split("<x:ClientData").skip(1) {
            let shape = shape.split("</x:ClientData").next().unwrap_or("");
            let num = |t: &str| shape.split_once(&format!("<x:{t}>")).and_then(|s| s.1.split('<').next()?.trim().parse::<u32>().ok());
            if let (Some(row), Some(col), true) = (num("Row"), num("Column"), shape.contains("<x:Visible")) {
                shown.push(Pos { row: row + 1, col });
            }
        }
    }
    for r in rels.iter().filter(|r| r.kind == "comments") {
        let Some(text) = part(&r.target) else { continue };
        let Ok(doc) = Document::parse(&text) else { continue };
        let root = doc.root_element();
        let who: Vec<&str> = child(&root, NS_MAIN, "authors").map(|a| children(&a, NS_MAIN, "author").map(|n| n.text().unwrap_or("")).collect()).unwrap_or_default();
        for c in child(&root, NS_MAIN, "commentList").iter().flat_map(|l| children(l, NS_MAIN, "comment")) {
            let Some(p) = attr(&c, "ref").and_then(parse_ref) else { continue };
            let author = attr(&c, "authorId").and_then(|i| who.get(i.parse::<usize>().ok()?)).filter(|a| !a.starts_with("tc={")).map_or("", |a| *a);
            let text = child(&c, NS_MAIN, "text").map(|t| all_text(&t)).unwrap_or_default();
            // Excel writes who it is in the text too.
            let text = text.strip_prefix(author).and_then(|t| t.strip_prefix(':')).filter(|_| !author.is_empty()).map_or(text.as_str(), str::trim_start);
            out.notes.insert(ref_name(p), Note { author: author.into(), date: String::new(), text: short(text), shown: shown.contains(&p) });
        }
    }
    // A talk stands for the note that is there for programs that know none.
    let mut talks: BTreeMap<String, Note> = BTreeMap::new();
    for r in rels.iter().filter(|r| r.kind == "threadedComment") {
        let Some(text) = part(&r.target) else { continue };
        let Ok(doc) = Document::parse(&text) else { continue };
        for c in doc.root_element().children().filter(|n| n.has_tag_name((NS_TALK, "threadedComment"))) {
            let Some(p) = attr(&c, "ref").and_then(parse_ref) else { continue };
            let who = attr(&c, "personId").and_then(|i| people.get(i)).cloned().unwrap_or_default();
            let text = c.children().find(|n| n.has_tag_name((NS_TALK, "text"))).and_then(|t| t.text()).unwrap_or("").to_string();
            let date = attr(&c, "dT").unwrap_or("").to_string();
            talks
                .entry(ref_name(p))
                .and_modify(|n| n.text = short(&format!("{}\n\n{who}: {text}", n.text)))
                .or_insert(Note { author: who, date, text: short(&text), shown: false });
        }
    }
    out.notes.extend(talks);
    let old = child(root, NS_MAIN, "dataValidations");
    for v in old.iter().flat_map(|l| children(l, NS_MAIN, "dataValidation")) {
        let f = |n: &str| child(&v, NS_MAIN, n).and_then(|f| f.text());
        out.checks.extend(read_check(&v, ranges(attr(&v, "sqref").unwrap_or("")), f("formula1"), f("formula2")));
    }
    for v in child(root, NS_MAIN, "extLst").iter().flat_map(|e| e.descendants()).filter(|n| n.has_tag_name((NS_X14, "dataValidation"))) {
        let of = |n: &str| v.children().find(|c| c.has_tag_name((NS_X14, n))).and_then(|f| child(&f, NS_XM, "f")).and_then(|f| f.text());
        out.checks.extend(read_check(&v, ranges(child(&v, NS_XM, "sqref").and_then(|s| s.text()).unwrap_or("")), of("formula1"), of("formula2")));
    }
    out
}

fn read_check(v: &Node, ranges: Vec<(Pos, Pos)>, one: Option<&str>, two: Option<&str>) -> Option<Check> {
    if ranges.is_empty() {
        return None;
    }
    let one = one.map(str::trim).filter(|f| !f.is_empty());
    let what = match attr(v, "type").unwrap_or("none") {
        "list" => {
            let f = one?;
            match f.strip_prefix('"').and_then(|f| f.strip_suffix('"')).filter(|f| !f.replace("\"\"", "").contains('"')) {
                Some(l) => What::List(l.replace("\"\"", "\"").split(',').map(|i| i.trim().to_string()).filter(|i| !i.is_empty()).collect()),
                None => What::From(formula_in(f)),
            }
        }
        "custom" => What::Formula(formula_in(one?)),
        "none" => What::Any,
        k => {
            let kind = KINDS.iter().find(|x| x.0 == k)?.1;
            let is = COMPARE.iter().find(|c| Some(c.0) == attr(v, "operator")).map_or(Is::Between, |c| c.1);
            let list: Vec<String> = [one, two.map(str::trim).filter(|_| matches!(is, Is::Between | Is::Outside))].into_iter().flatten().map(formula_in).collect();
            if list.is_empty() {
                return None;
            }
            What::Number(kind, is, list)
        }
    };
    let say = |a: &str, b: &str, on: bool| if on { (unescaped(attr(v, a).unwrap_or("")), unescaped(attr(v, b).unwrap_or(""))) } else { Default::default() };
    Some(Check {
        base: corner(&ranges),
        ranges,
        what,
        blank: yes(v, "allowBlank", false),
        // The name says the opposite of what it does.
        arrow: !yes(v, "showDropDown", false),
        alert: yes(v, "showErrorMessage", false).then(|| match attr(v, "errorStyle") {
            Some("warning") => Alert::Warning,
            Some("information") => Alert::Info,
            _ => Alert::Stop,
        }),
        // Kept when nothing shows them, as `alert` says.
        error: say("errorTitle", "error", true),
        hint: say("promptTitle", "prompt", yes(v, "showInputMessage", false)),
    })
}

/// What a sheet's extras are in a file.
#[derive(Default)]
pub struct Made {
    /// `<dataValidations>` and `<hyperlinks>`.
    pub checks: String,
    pub links: String,
    /// The relations: end of the type, where to, outside of the file. They are `rIdX1`,
    /// `rIdX2`, ...
    pub rels: Vec<(&'static str, String, bool)>,
    /// `<legacyDrawing>`.
    pub drawing: String,
    /// The parts of the notes.
    pub parts: Vec<(String, String)>,
    /// The type of the notes, for the list of parts.
    pub overrides: String,
}

pub fn write(x: &Extras, n: usize) -> Made {
    let mut out = Made::default();
    let list: String = x.checks.iter().map(|c| check_xml(&c.cornered())).collect();
    if !list.is_empty() {
        out.checks = format!("<dataValidations count=\"{}\">{list}</dataValidations>", x.checks.len());
    }
    for l in &x.links {
        let at = if l.from == l.to { ref_name(l.from) } else { format!("{}:{}", ref_name(l.from), ref_name(l.to)) };
        let tip = if l.tip.is_empty() { String::new() } else { format!(" tooltip=\"{}\"", xml_escape(&l.tip)) };
        let to = match l.target.strip_prefix('#') {
            Some(p) => format!(" location=\"{}\"", xml_escape(p)),
            None => {
                out.rels.push(("hyperlink", l.target.clone(), true));
                format!(" r:id=\"rIdX{}\"", out.rels.len())
            }
        };
        out.links.push_str(&format!("<hyperlink ref=\"{at}\"{to}{tip}/>"));
    }
    if !out.links.is_empty() {
        out.links = format!("<hyperlinks>{}</hyperlinks>", out.links);
    }
    if x.notes.is_empty() {
        return out;
    }
    let mut who: Vec<&str> = x.notes.values().map(|n| n.author.as_str()).collect();
    who.sort_unstable();
    who.dedup();
    let mut notes: Vec<(Pos, &Note)> = x.notes.iter().filter_map(|(k, n)| Some((parse_ref(k)?, n))).collect();
    notes.sort_by_key(|n| (n.0.row, n.0.col));
    let mut list = String::new();
    let mut shapes = String::new();
    for (i, (p, note)) in notes.iter().enumerate() {
        let author = who.iter().position(|w| *w == note.author).unwrap_or(0);
        list.push_str(&format!("<comment ref=\"{}\" authorId=\"{author}\"><text><r><t xml:space=\"preserve\">{}</t></r></text></comment>", ref_name(*p), xml_escape(&note.text)));
        let (row, col) = (p.row - 1, p.col);
        shapes.push_str(&format!(
            "<v:shape id=\"_x0000_s{}\" type=\"#_x0000_t202\" style=\"position:absolute;width:160pt;height:80pt;z-index:{};visibility:{}\" fillcolor=\"#ffffe1\" o:insetmode=\"auto\"><v:fill color2=\"#ffffe1\"/><v:shadow color=\"black\" obscured=\"t\"/><v:path o:connecttype=\"none\"/><v:textbox style=\"mso-direction-alt:auto\"><div style=\"text-align:left\"></div></v:textbox><x:ClientData ObjectType=\"Note\"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>{}, 15, {}, 2, {}, 31, {}, 8</x:Anchor><x:AutoFill>False</x:AutoFill><x:Row>{row}</x:Row><x:Column>{col}</x:Column>{}</x:ClientData></v:shape>",
            1024 * n + 1 + i,
            i + 1,
            if note.shown { "visible" } else { "hidden" },
            col + 1,
            row.saturating_sub(1),
            col + 3,
            row + 4,
            if note.shown { "<x:Visible/>" } else { "" }
        ));
    }
    let authors: String = who.iter().map(|w| format!("<author>{}</author>", xml_escape(w))).collect();
    out.parts.push((format!("xl/comments{n}.xml"), format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<comments xmlns=\"{NS_MAIN}\"><authors>{authors}</authors><commentList>{list}</commentList></comments>")));
    out.parts.push((
        format!("xl/drawings/vmlDrawing{n}.vml"),
        format!("<xml xmlns:v=\"urn:schemas-microsoft-com:vml\" xmlns:o=\"urn:schemas-microsoft-com:office:office\" xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><o:shapelayout v:ext=\"edit\"><o:idmap v:ext=\"edit\" data=\"{n}\"/></o:shapelayout><v:shapetype id=\"_x0000_t202\" coordsize=\"21600,21600\" o:spt=\"202\" path=\"m,l,21600r21600,l21600,xe\"><v:stroke joinstyle=\"miter\"/><v:path gradientshapeok=\"t\" o:connecttype=\"rect\"/></v:shapetype>{shapes}</xml>"),
    ));
    out.overrides = format!("<Override PartName=\"/xl/comments{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml\"/>");
    out.rels.push(("comments", format!("../comments{n}.xml"), false));
    out.rels.push(("vmlDrawing", format!("../drawings/vmlDrawing{n}.vml"), false));
    out.drawing = format!("<legacyDrawing r:id=\"rIdX{}\"/>", out.rels.len());
    out
}

fn check_xml(c: &Check) -> String {
    let mut a = String::new();
    let f = |f: &str| xml_escape(&formula_out(f));
    let quoted = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    let (mut one, mut two) = (String::new(), String::new());
    match &c.what {
        What::Any => {}
        // There a comma always begins the next one.
        What::List(l) if l.iter().any(|i| i.contains(',')) || l.iter().map(|i| i.len() + 1).sum::<usize>() > 255 => {
            a.push_str(" type=\"custom\"");
            let at = ref_name(corner(&c.ranges));
            one = xml_escape(&format!("OR({})", l.iter().map(|i| format!("{at}={}", quoted(i))).collect::<Vec<_>>().join(",")));
        }
        What::List(l) => {
            a.push_str(" type=\"list\"");
            one = xml_escape(&quoted(&l.join(",")));
        }
        What::From(x) => {
            a.push_str(" type=\"list\"");
            one = f(x);
        }
        What::Formula(x) => {
            a.push_str(" type=\"custom\"");
            one = f(x);
        }
        What::Number(k, is, list) => {
            a.push_str(&format!(" type=\"{}\"", KINDS.iter().find(|x| x.1 == *k).map_or("decimal", |x| x.0)));
            if *is != Is::Between {
                a.push_str(&format!(" operator=\"{}\"", COMPARE.iter().find(|x| x.1 == *is).map_or("equal", |x| x.0)));
            }
            one = list.first().map(|x| f(x)).unwrap_or_default();
            two = list.get(1).map(|x| f(x)).unwrap_or_default();
        }
    }
    if c.blank {
        a.push_str(" allowBlank=\"1\"");
    }
    if !c.arrow {
        a.push_str(" showDropDown=\"1\"");
    }
    match c.alert {
        Some(Alert::Warning) => a.push_str(" errorStyle=\"warning\""),
        Some(Alert::Info) => a.push_str(" errorStyle=\"information\""),
        _ => {}
    }
    let mut say = |on: &str, names: (&str, &str), t: &(String, String), shows: bool| {
        if shows {
            a.push_str(&format!(" {on}=\"1\""));
        }
        for (n, v, most) in [(names.0, &t.0, 32), (names.1, &t.1, 255)] {
            if !v.is_empty() {
                a.push_str(&format!(" {n}=\"{}\"", xml_escape(&v.chars().take(most).collect::<String>())));
            }
        }
    };
    say("showInputMessage", ("promptTitle", "prompt"), &c.hint, c.hint != Default::default());
    say("showErrorMessage", ("errorTitle", "error"), &c.error, c.alert.is_some());
    let at: Vec<String> = c.ranges.iter().map(|(a, b)| if a == b { ref_name(*a) } else { format!("{}:{}", ref_name(*a), ref_name(*b)) }).collect();
    let part = |n: &str, f: &str| if f.is_empty() { String::new() } else { format!("<{n}>{f}</{n}>") };
    format!("<dataValidation{a} sqref=\"{}\">{}{}</dataValidation>", at.join(" "), part("formula1", &one), part("formula2", &two))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extras::tests::sample;

    #[test]
    fn extras_stay_in_a_file() {
        let wb = sample();
        let back = crate::xlsx::import(&crate::xlsx::export(&wb).unwrap()).unwrap();
        assert_eq!(back.sheets[0].extras, wb.sheets[0].extras);
        let list = Check { what: What::List(vec!["a,b".into(), "c".into()]), ..wb.sheets[0].extras.checks[0].clone() };
        assert!(check_xml(&list).contains("<formula1>OR(B1=&quot;a,b&quot;,B1=&quot;c&quot;)</formula1>"));
    }

    #[test]
    fn a_talk_is_a_note() {
        let sheet = Document::parse("<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"/>").unwrap();
        let rels = read_rels("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"a\" Type=\"http://schemas.microsoft.com/office/2017/10/relationships/threadedComment\" Target=\"../threadedComments/t.xml\"/></Relationships>");
        let talk = format!("<ThreadedComments xmlns=\"{NS_TALK}\"><threadedComment ref=\"B2\" dT=\"2024-01-02T03:04:05.00\" personId=\"x\"><text>One?</text></threadedComment><threadedComment ref=\"B2\" personId=\"y\"><text>Two.</text></threadedComment></ThreadedComments>");
        let people = [("x".to_string(), "Ada".to_string()), ("y".to_string(), "Bob".to_string())].into();
        let e = read(&sheet.root_element(), &rels, &mut |_| Some(talk.clone()), &people);
        assert_eq!((e.notes["B2"].author.as_str(), e.notes["B2"].text.as_str()), ("Ada", "One?\n\nBob: Two."));
    }
}
