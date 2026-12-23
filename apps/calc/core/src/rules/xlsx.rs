//! Conditional formats in `.xlsx` sheets: the plain ones, and the ones newer programs keep
//! in an extension (`x14`).

use roxmltree::{Document, Node};

use super::{corner, Bars, Dress, Icons, Is, Mark, Origin, Rule, Stop, Test, Then, Words};
use crate::engine::{parse_range, ref_name, Pos, MAX_ROWS};
use crate::numfmt::NumFormat;
use crate::workbook::{xml_escape, Sheet};
use crate::xlsx::{attr, border_body, child, children, color_of, formula_in, formula_out, palette, read_border, read_font, Styles, Theme, NS_MAIN};

const NS_X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const NS_XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";
/// The extension of a bar's rule, and the one of the sheet.
const URI_BAR: &str = "{B025F937-C7B1-47D3-B67F-A62EFF666E3E}";
const URI_RULES: &str = "{78C0D931-6437-407d-A8EE-F0AAD7539E65}";
/// Sets of pictures that only the extension knows.
const NEW_SETS: [&str; 4] = ["3Stars", "3Triangles", "5Boxes", "NoIcons"];

const COMPARE: [(&str, Is); 8] = [("equal", Is::Equal), ("notEqual", Is::Other), ("lessThan", Is::Less), ("greaterThan", Is::More), ("lessThanOrEqual", Is::AtMost), ("greaterThanOrEqual", Is::AtLeast), ("between", Is::Between), ("notBetween", Is::Outside)];
const WORDS: [(&str, &str, Words); 4] = [("containsText", "containsText", Words::Has), ("notContainsText", "notContains", Words::HasNot), ("beginsWith", "beginsWith", Words::Begins), ("endsWith", "endsWith", Words::Ends)];
const MARKS: [(&str, Mark); 8] = [("min", Mark::Least), ("max", Mark::Most), ("autoMin", Mark::AutoLeast), ("autoMax", Mark::AutoMost), ("num", Mark::Number), ("percent", Mark::Percent), ("percentile", Mark::Percentile), ("formula", Mark::Formula)];

/// What the rules of a file take from its other parts: the looks in its `<dxfs>`, its colors.
#[derive(Default)]
pub struct Looks {
    dresses: Vec<Dress>,
    theme: Theme,
    own: Vec<u32>,
}

impl Looks {
    pub(crate) fn dresses(&self) -> &[Dress] {
        &self.dresses
    }

    pub fn read(styles: &str, theme: &Theme) -> Looks {
        let mut out = Looks { theme: theme.clone(), ..Default::default() };
        // Most files have none: one look at the text tells.
        if let Some(doc) = styles.contains("dxf>").then(|| Document::parse(styles).ok()).flatten() {
            let root = doc.root_element();
            out.own = palette(&root);
            out.dresses = child(&root, NS_MAIN, "dxfs").map(|l| children(&l, NS_MAIN, "dxf").map(|d| read_dress(&d, theme, &out.own)).collect()).unwrap_or_default();
        }
        out
    }
}

fn read_dress(d: &Node, theme: &Theme, own: &[u32]) -> Dress {
    let mut out = Dress::default();
    if let Some(f) = child(d, NS_MAIN, "font") {
        let font = read_font(&f, theme, own);
        let said = |name: &str, on: bool| child(&f, NS_MAIN, name).map(|_| on);
        out = Dress { b: said("b", font.b), i: said("i", font.i), u: said("u", font.u), s: said("strike", font.s), color: color_of(child(&f, NS_MAIN, "color"), theme, own), size: font.size, font: font.font, ..out };
    }
    if let Some(p) = child(d, NS_MAIN, "fill").and_then(|f| child(&f, NS_MAIN, "patternFill")) {
        // Here a plain fill is in the color of the ground.
        let (front, back) = (color_of(child(&p, NS_MAIN, "fgColor"), theme, own), color_of(child(&p, NS_MAIN, "bgColor"), theme, own));
        out.fill = if attr(&p, "patternType") == Some("none") { None } else { back.or(front) };
    }
    out.border = child(d, NS_MAIN, "border").and_then(|b| read_border(&b, theme, own));
    out.num = child(d, NS_MAIN, "numFmt").and_then(|n| attr(&n, "formatCode").and_then(NumFormat::from_code));
    out
}

pub fn read_ranges(text: &str) -> Vec<(Pos, Pos)> {
    text.split_whitespace().filter_map(|r| parse_range(r, MAX_ROWS)).collect()
}

fn on(n: &Node, name: &str, or: bool) -> bool {
    attr(n, name).map_or(or, |v| v == "1" || v == "true")
}

fn read_stop(n: &Node) -> Stop {
    let at = MARKS.iter().find(|m| Some(m.0) == attr(n, "type")).map_or(Mark::Number, |m| m.1);
    let raw = attr(n, "val").map(str::to_string).or_else(|| child(n, NS_XM, "f").and_then(|f| f.text().map(str::to_string))).unwrap_or_default();
    let raw = raw.trim();
    let value = if raw.is_empty() || raw.parse::<f64>().is_ok() { raw.to_string() } else { formula_in(raw) };
    Stop { at, value }
}

/// The rules of a sheet, first the one that counts first.
pub fn read(root: &Node, looks: &Looks) -> Vec<Rule> {
    let (dresses, theme, own) = (&looks.dresses, &looks.theme, looks.own.as_slice());
    // With its rank and the name its other half goes by.
    let mut out: Vec<(i64, Option<String>, Rule)> = Vec::new();
    for f in children(root, NS_MAIN, "conditionalFormatting") {
        let ranges = read_ranges(attr(&f, "sqref").unwrap_or(""));
        for r in children(&f, NS_MAIN, "cfRule") {
            let id = r.descendants().find(|n| n.has_tag_name((NS_X14, "id"))).and_then(|n| n.text()).map(|t| t.trim().to_string());
            let dress = attr(&r, "dxfId").and_then(|v| v.parse::<usize>().ok()).and_then(|i| dresses.get(i)).cloned().unwrap_or_default();
            let formulas: Vec<String> = children(&r, NS_MAIN, "formula").map(|f| formula_in(f.text().unwrap_or(""))).collect();
            if let Some(rule) = read_rule(&r, NS_MAIN, ranges.clone(), &formulas, dress, theme, own) {
                out.push((rank(&r), id, rule));
            }
        }
    }
    for f in child(root, NS_MAIN, "extLst").into_iter().flat_map(|e| e.descendants()).filter(|n| n.has_tag_name((NS_X14, "conditionalFormatting"))) {
        let ranges = read_ranges(child(&f, NS_XM, "sqref").and_then(|s| s.text()).unwrap_or(""));
        for r in f.children().filter(|n| n.has_tag_name((NS_X14, "cfRule"))) {
            let half = attr(&r, "id").and_then(|id| out.iter_mut().find(|o| o.1.as_deref() == Some(id)));
            let known = half.as_ref().and_then(|o| if let Test::Bars(b) = &o.2.test { Some(b.color.clone()) } else { None });
            let dress = r.children().find(|n| n.has_tag_name((NS_X14, "dxf"))).map(|d| read_dress(&d, theme, own)).unwrap_or_default();
            let formulas: Vec<String> = r.children().filter(|n| n.has_tag_name((NS_XM, "f"))).map(|f| formula_in(f.text().unwrap_or(""))).collect();
            let Some(mut rule) = read_rule(&r, NS_X14, ranges.clone(), &formulas, dress, theme, own) else { continue };
            match half {
                Some(o) => {
                    if let (Test::Bars(b), Some(c)) = (&mut rule.test, known) {
                        b.color = c;
                    }
                    if let (Test::Bars(b), Test::Bars(old)) = (&mut rule.test, &o.2.test) {
                        // Some programs leave out here what the plain half says.
                        for (new, old) in [(&mut b.from, &old.from), (&mut b.to, &old.to)] {
                            if new.value.is_empty() && matches!(new.at, Mark::Number | Mark::Percent | Mark::Percentile | Mark::Formula) {
                                new.clone_from(old);
                            }
                        }
                    }
                    o.2.test = rule.test;
                }
                None => out.push((rank(&r), None, rule)),
            }
        }
    }
    out.sort_by_key(|r| r.0);
    out.into_iter().map(|r| r.2).filter(|r| !r.ranges.is_empty()).collect()
}

fn rank(r: &Node) -> i64 {
    attr(r, "priority").and_then(|p| p.parse().ok()).unwrap_or(0)
}

fn read_rule(r: &Node, ns: &str, ranges: Vec<(Pos, Pos)>, formulas: &[String], dress: Dress, theme: &Theme, own: &[u32]) -> Option<Rule> {
    let kind = attr(r, "type")?;
    let part = |name: &str| r.children().find(|n| n.has_tag_name((ns, name)));
    let first = || formulas.first().cloned();
    let test = match kind {
        "cellIs" => Test::Cell(COMPARE.iter().find(|c| Some(c.0) == attr(r, "operator"))?.1, if formulas.is_empty() { return None } else { formulas.to_vec() }),
        "expression" => Test::Formula(first()?),
        "top10" => Test::Top { count: attr(r, "rank").and_then(|v| v.parse().ok()).unwrap_or(10), percent: on(r, "percent", false), low: on(r, "bottom", false) },
        "aboveAverage" => Test::Average { above: on(r, "aboveAverage", true), equal: on(r, "equalAverage", false), spread: attr(r, "stdDev").and_then(|v| v.parse().ok()).unwrap_or(0) },
        "duplicateValues" | "uniqueValues" => Test::Repeated(kind == "duplicateValues"),
        "containsBlanks" | "notContainsBlanks" => Test::Blank(kind == "containsBlanks"),
        "containsErrors" | "notContainsErrors" => Test::Wrong(kind == "containsErrors"),
        "timePeriod" => Test::Period(attr(r, "timePeriod")?.into()),
        "colorScale" => {
            let s = part("colorScale")?;
            let stops = s.children().filter(|n| n.has_tag_name((ns, "cfvo"))).map(|n| read_stop(&n));
            let colors = s.children().filter(|n| n.has_tag_name((ns, "color"))).map(|n| color_of(Some(n), theme, own).unwrap_or_else(|| "#ffffff".into()));
            Test::Scale(stops.zip(colors).collect())
        }
        "dataBar" => {
            let b = part("dataBar")?;
            let color = |name: &str| color_of(b.children().find(|n| n.has_tag_name((ns, name))), theme, own);
            let mut stops = b.children().filter(|n| n.has_tag_name((ns, "cfvo"))).map(|n| read_stop(&n));
            let new = ns == NS_X14;
            let length = |name: &str, or: u32| attr(&b, name).and_then(|v| v.parse().ok()).unwrap_or(or);
            let main = color("fillColor").or_else(|| color("color")).unwrap_or_else(|| "#638ec6".into());
            Test::Bars(Bars {
                from: stops.next()?,
                to: stops.next()?,
                negative: color("negativeFillColor").filter(|_| new && !on(&b, "negativeBarColorSameAsPositive", false)),
                axis: color("axisColor"),
                origin: match attr(&b, "axisPosition") {
                    Some("middle") => Origin::Middle,
                    Some("none") => Origin::None,
                    _ if new => Origin::Auto,
                    _ => Origin::None,
                },
                gradient: !new || on(&b, "gradient", true),
                values: on(&b, "showValue", true),
                lengths: (length("minLength", 10), length("maxLength", 90)),
                leftward: attr(&b, "direction") == Some("rightToLeft"),
                color: main,
            })
        }
        "iconSet" => {
            let s = part("iconSet")?;
            Test::Icons(Icons {
                set: attr(&s, "iconSet").unwrap_or("3TrafficLights1").into(),
                stops: s.children().filter(|n| n.has_tag_name((ns, "cfvo"))).map(|n| (read_stop(&n), on(&n, "gte", true))).collect(),
                reverse: on(&s, "reverse", false),
                values: on(&s, "showValue", true),
                own: s.children().filter(|n| n.has_tag_name((ns, "cfIcon"))).filter_map(|n| Some((attr(&n, "iconSet")?.to_string(), attr(&n, "iconId")?.parse().ok()?))).collect(),
            })
        }
        k => {
            let words = WORDS.iter().find(|w| w.0 == k)?.2;
            // The words themselves, or the cell they are in; else the formula says it all.
            match (attr(r, "text"), formulas.get(1)) {
                (_, Some(cell)) => Test::Text(words, cell.clone()),
                (Some(t), None) => Test::Text(words, format!("=\"{}\"", t.replace('"', "\"\""))),
                _ => Test::Formula(first()?),
            }
        }
    };
    Some(Rule { base: corner(&ranges), ranges, test, dress, then: if on(r, "stopIfTrue", false) { Then::Nothing } else { Then::More } })
}

/// A look as a `<dxf>`.
pub fn dress_xml(d: &Dress, styles: &mut Styles) -> String {
    let mut s = String::from("<dxf>");
    let mut font = String::new();
    let mut flag = |name: &str, v: Option<bool>| {
        if let Some(v) = v {
            font.push_str(&format!("<{name}{}/>", if v { "" } else if name == "u" { " val=\"none\"" } else { " val=\"0\"" }));
        }
    };
    flag("b", d.b);
    flag("i", d.i);
    flag("strike", d.s);
    flag("u", d.u);
    let rgb = |c: &str| format!("rgb=\"FF{}\"", c.trim_start_matches('#').to_uppercase());
    if let Some(z) = d.size {
        font.push_str(&format!("<sz val=\"{z}\"/>"));
    }
    if let Some(c) = &d.color {
        font.push_str(&format!("<color {}/>", rgb(c)));
    }
    if let Some(n) = &d.font {
        font.push_str(&format!("<name val=\"{}\"/>", xml_escape(n)));
    }
    if !font.is_empty() {
        s.push_str(&format!("<font>{font}</font>"));
    }
    if let Some(n) = &d.num {
        s.push_str(&format!("<numFmt numFmtId=\"{}\" formatCode=\"{}\"/>", styles.num_fmt_id(n), xml_escape(&n.code())));
    }
    if let Some(c) = &d.fill {
        s.push_str(&format!("<fill><patternFill><bgColor {}/></patternFill></fill>", rgb(c)));
    }
    if let Some(b) = &d.border {
        s.push_str("<border>");
        for (name, side) in [("left", &b.left), ("right", &b.right), ("top", &b.top), ("bottom", &b.bottom)] {
            if let Some(v) = side {
                s.push_str(&format!("<{name}{}</{name}>", border_body(v, "")));
            }
        }
        s.push_str("</border>");
    }
    s.push_str("</dxf>");
    s
}

fn stop_xml(s: &Stop, new: bool, more: &str) -> String {
    let kind = MARKS.iter().find(|m| m.1 == s.at).map_or("num", |m| m.0);
    // Only newer ones have these.
    let kind = if new { kind } else { kind.trim_start_matches("auto") }.to_string();
    let kind = if new { kind } else { kind.to_lowercase() };
    let value = if s.value.starts_with('=') { formula_out(&s.value) } else { s.value.clone() };
    match (new, value.is_empty()) {
        (true, true) => format!("<x14:cfvo type=\"{kind}\"{more}/>"),
        (true, false) => format!("<x14:cfvo type=\"{kind}\"{more}><xm:f>{}</xm:f></x14:cfvo>", xml_escape(&value)),
        (false, true) => format!("<cfvo type=\"{kind}\"{more}/>"),
        (false, false) => format!("<cfvo type=\"{kind}\" val=\"{}\"{more}/>", xml_escape(&value)),
    }
}

/// The rules of a sheet as `<conditionalFormatting>` elements, and as what goes in the
/// sheet's extensions. `sheet`: which one it is, for names nothing else has.
pub fn write(s: &Sheet, sheet: usize, styles: &mut Styles) -> (String, String) {
    let (mut out, mut ext) = (String::new(), String::new());
    for (i, r) in s.rules.iter().enumerate() {
        let r = r.cornered();
        let at = ref_name(r.base);
        let ranges = r.ranges.iter().map(|(a, b)| if a == b { ref_name(*a) } else { format!("{}:{}", ref_name(*a), ref_name(*b)) }).collect::<Vec<_>>().join(" ");
        let rank = i + 1;
        let id = format!("{{4C495445-0000-4000-8{sheet:03X}-{rank:012X}}}");
        let mut more = if r.dress == Dress::default() { String::new() } else { format!(" dxfId=\"{}\"", styles.dress(&r.dress)) };
        more.push_str(&format!(" priority=\"{rank}\""));
        if r.then != Then::More {
            more.push_str(" stopIfTrue=\"1\"");
        }
        let formula = |f: &str| format!("<formula>{}</formula>", xml_escape(&formula_out(f)));
        let plain = |kind: &str, attrs: String, body: String| if body.is_empty() { format!("<cfRule type=\"{kind}\"{more}{attrs}/>") } else { format!("<cfRule type=\"{kind}\"{more}{attrs}>{body}</cfRule>") };
        let mut new = String::new();
        let rule = match &r.test {
            Test::Cell(is, f) => plain("cellIs", format!(" operator=\"{}\"", COMPARE.iter().find(|c| c.1 == *is).map_or("equal", |c| c.0)), f.iter().map(|f| formula(f)).collect()),
            Test::Formula(f) => plain("expression", String::new(), formula(f)),
            Test::Top { count, percent, low } => plain("top10", format!("{}{} rank=\"{count}\"", if *percent { " percent=\"1\"" } else { "" }, if *low { " bottom=\"1\"" } else { "" }), String::new()),
            Test::Average { above, equal, spread } => {
                let spread = if *spread > 0 { format!(" stdDev=\"{spread}\"") } else { String::new() };
                plain("aboveAverage", format!("{}{}{spread}", if *above { "" } else { " aboveAverage=\"0\"" }, if *equal { " equalAverage=\"1\"" } else { "" }), String::new())
            }
            Test::Repeated(more) => plain(if *more { "duplicateValues" } else { "uniqueValues" }, String::new(), String::new()),
            Test::Blank(yes) => plain(if *yes { "containsBlanks" } else { "notContainsBlanks" }, String::new(), formula(&format!("=LEN(TRIM({at})){}0", if *yes { "=" } else { ">" }))),
            Test::Wrong(yes) => plain(if *yes { "containsErrors" } else { "notContainsErrors" }, String::new(), formula(&if *yes { format!("=ISERROR({at})") } else { format!("=NOT(ISERROR({at}))") })),
            // There is no name for a year.
            Test::Period(p) if p.ends_with("Year") => plain("expression", String::new(), formula(&period_formula(p, &at))),
            Test::Period(p) => plain("timePeriod", format!(" timePeriod=\"{}\"", xml_escape(p)), formula(&period_formula(p, &at))),
            Test::Text(words, of) => {
                let w = &of[1..];
                let f = match words {
                    Words::Has => format!("=NOT(ISERROR(SEARCH({w},{at})))"),
                    Words::HasNot => format!("=ISERROR(SEARCH({w},{at}))"),
                    Words::Begins => format!("=LEFT({at},LEN({w}))={w}"),
                    Words::Ends => format!("=RIGHT({at},LEN({w}))={w}"),
                };
                let (kind, op) = WORDS.iter().find(|k| k.2 == *words).map_or(("containsText", "containsText"), |k| (k.0, k.1));
                match w.strip_prefix('"').and_then(|w| w.strip_suffix('"')) {
                    Some(t) => plain(kind, format!(" operator=\"{op}\" text=\"{}\"", xml_escape(&t.replace("\"\"", "\""))), formula(&f)),
                    None => plain("expression", String::new(), formula(&f)),
                }
            }
            Test::Scale(stops) => {
                let colors: String = stops.iter().map(|s| format!("<color rgb=\"FF{}\"/>", s.1.trim_start_matches('#').to_uppercase())).collect();
                plain("colorScale", String::new(), format!("<colorScale>{}{colors}</colorScale>", stops.iter().map(|s| stop_xml(&s.0, false, "")).collect::<String>()))
            }
            Test::Bars(b) => {
                let rgb = |c: &str| format!("rgb=\"FF{}\"", c.trim_start_matches('#').to_uppercase());
                let hides = if b.values { "" } else { " showValue=\"0\"" };
                let mut a = format!(" minLength=\"{}\" maxLength=\"{}\"{hides}", b.lengths.0, b.lengths.1);
                if !b.gradient {
                    a.push_str(" gradient=\"0\"");
                }
                if b.leftward {
                    a.push_str(" direction=\"rightToLeft\"");
                }
                if b.negative.is_none() {
                    a.push_str(" negativeBarColorSameAsPositive=\"1\"");
                }
                a.push_str(match b.origin {
                    Origin::Auto => "",
                    Origin::Middle => " axisPosition=\"middle\"",
                    Origin::None => " axisPosition=\"none\"",
                });
                let below = b.negative.as_ref().map(|c| format!("<x14:negativeFillColor {}/>", rgb(c))).unwrap_or_default();
                let axis = if b.origin == Origin::None { String::new() } else { format!("<x14:axisColor {}/>", rgb(b.axis.as_deref().unwrap_or("#000000"))) };
                new = format!("<x14:cfRule type=\"dataBar\" id=\"{id}\"><x14:dataBar{a}>{}{}{below}{axis}</x14:dataBar></x14:cfRule>", stop_xml(&b.from, true, ""), stop_xml(&b.to, true, ""));
                plain(
                    "dataBar",
                    String::new(),
                    format!(
                        "<dataBar{hides}>{}{}<color {}/></dataBar><extLst><ext xmlns:x14=\"{NS_X14}\" uri=\"{URI_BAR}\"><x14:id>{id}</x14:id></ext></extLst>",
                        stop_xml(&b.from, false, ""),
                        stop_xml(&b.to, false, ""),
                        rgb(&b.color)
                    ),
                )
            }
            Test::Icons(set) => {
                let is_new = !set.own.is_empty() || NEW_SETS.contains(&set.set.as_str());
                let gte = |on: bool| if on { "" } else { " gte=\"0\"" };
                let stops: String = set.stops.iter().map(|(s, with)| stop_xml(s, is_new, gte(*with))).collect();
                let mut a = format!(" iconSet=\"{}\"", xml_escape(&set.set));
                if !set.values {
                    a.push_str(" showValue=\"0\"");
                }
                if set.reverse {
                    a.push_str(" reverse=\"1\"");
                }
                if is_new {
                    if !set.own.is_empty() {
                        a.push_str(" custom=\"1\"");
                    }
                    let own: String = set.own.iter().map(|(s, i)| format!("<x14:cfIcon iconSet=\"{}\" iconId=\"{i}\"/>", xml_escape(s))).collect();
                    new = format!("<x14:cfRule type=\"iconSet\" priority=\"{rank}\" id=\"{id}\"><x14:iconSet{a}>{stops}{own}</x14:iconSet></x14:cfRule>");
                    String::new()
                } else {
                    plain("iconSet", String::new(), format!("<iconSet{a}>{stops}</iconSet>"))
                }
            }
        };
        if !rule.is_empty() {
            out.push_str(&format!("<conditionalFormatting sqref=\"{ranges}\">{rule}</conditionalFormatting>"));
        }
        if !new.is_empty() {
            ext.push_str(&format!("<x14:conditionalFormatting xmlns:xm=\"{NS_XM}\">{new}<xm:sqref>{ranges}</xm:sqref></x14:conditionalFormatting>"));
        }
    }
    if !ext.is_empty() {
        ext = format!("<ext xmlns:x14=\"{NS_X14}\" uri=\"{URI_RULES}\"><x14:conditionalFormattings>{ext}</x14:conditionalFormattings></ext>");
    }
    (out, ext)
}

/// What programs that go by the formula read.
fn period_formula(p: &str, at: &str) -> String {
    let week = |by: i32| format!("=AND(FLOOR({at},1)>=TODAY()-WEEKDAY(TODAY())+1+{0},FLOOR({at},1)<TODAY()-WEEKDAY(TODAY())+8+{0})", 7 * by);
    let month = |by: i32| format!("=AND(MONTH({at})=MONTH(EDATE(TODAY(),{by})),YEAR({at})=YEAR(EDATE(TODAY(),{by})))");
    match p {
        "today" => format!("=FLOOR({at},1)=TODAY()"),
        "yesterday" => format!("=FLOOR({at},1)=TODAY()-1"),
        "tomorrow" => format!("=FLOOR({at},1)=TODAY()+1"),
        "last7Days" => format!("=AND(TODAY()-FLOOR({at},1)<=6,FLOOR({at},1)<=TODAY())"),
        "lastWeek" => week(-1),
        "nextWeek" => week(1),
        "lastMonth" => month(-1),
        "nextMonth" => month(1),
        "thisMonth" => month(0),
        "lastYear" => format!("=YEAR({at})=YEAR(TODAY())-1"),
        "thisYear" => format!("=YEAR({at})=YEAR(TODAY())"),
        "nextYear" => format!("=YEAR({at})=YEAR(TODAY())+1"),
        _ => week(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::tests::sample;

    #[test]
    fn rules_stay_in_a_file() {
        let mut w = sample();
        w.sheets[0].rules.push(Rule {
            ranges: vec![(Pos { row: 2, col: 1 }, Pos { row: 9, col: 1 })],
            base: Pos { row: 2, col: 1 },
            test: Test::Icons(Icons { set: "3Stars".into(), stops: vec![(Stop { at: Mark::Number, value: "1".into() }, true), (Stop { at: Mark::Number, value: "2.5".into() }, true)], reverse: true, values: true, own: vec![("NoIcons".into(), 0), ("5Boxes".into(), 4)] }),
            dress: Dress::default(),
            then: Then::More,
        });
        let back = crate::xlsx::import(&crate::xlsx::export(&w).unwrap()).unwrap();
        for (a, b) in w.sheets[0].rules.iter().zip(&back.sheets[0].rules) {
            // Words in another cell are a formula there.
            if !matches!(&a.test, Test::Text(_, f) if !f.starts_with("=\"")) {
                assert_eq!(a, b);
            }
        }
        assert_eq!(w.sheets[0].rules.len(), back.sheets[0].rules.len());
        let all = (Pos { row: 1, col: 0 }, Pos { row: 9, col: 3 });
        let values = w.evaluate();
        assert_eq!(crate::rules::judge(&w, &values, 0, all), crate::rules::judge(&back, &back.evaluate(), 0, all));
    }
}
