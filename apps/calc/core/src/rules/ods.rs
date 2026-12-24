//! Conditional formats in `.ods` sheets: LibreOffice's own elements (`calcext`), and the
//! conditions other programs put in the cells' styles (`style:map`).

use std::collections::HashMap;

use roxmltree::Node;

use super::{corner, Bars, Dress, Icons, Is, Mark, Origin, Rule, Stop, Test, Then, Words};
use crate::engine::{parse_range, quote_sheet, ref_name, shift_formula, Pos, MAX_ROWS};
use crate::ods_io::{from_openformula, split_ref_part, to_openformula, NS_CALCEXT, NS_STYLE};
use crate::workbook::{clean_color, xml_escape, Sheet};

pub(crate) const COMPARE: [(&str, Is); 6] = [("!=", Is::Other), ("<=", Is::AtMost), (">=", Is::AtLeast), ("=", Is::Equal), ("<", Is::Less), (">", Is::More)];
const WORDS: [(&str, Words); 4] = [("contains-text", Words::Has), ("not-contains-text", Words::HasNot), ("begins-with", Words::Begins), ("ends-with", Words::Ends)];
const MARKS: [(&str, Mark); 8] = [("minimum", Mark::Least), ("maximum", Mark::Most), ("auto-minimum", Mark::AutoLeast), ("auto-maximum", Mark::AutoMost), ("number", Mark::Number), ("percent", Mark::Percent), ("percentile", Mark::Percentile), ("formula", Mark::Formula)];
const PERIODS: [(&str, &str); 13] = [
    ("today", "today"),
    ("yesterday", "yesterday"),
    ("tomorrow", "tomorrow"),
    ("last-7-days", "last7Days"),
    ("this-week", "thisWeek"),
    ("last-week", "lastWeek"),
    ("next-week", "nextWeek"),
    ("this-month", "thisMonth"),
    ("last-month", "lastMonth"),
    ("next-month", "nextMonth"),
    ("this-year", "thisYear"),
    ("last-year", "lastYear"),
    ("next-year", "nextYear"),
];

/// Splits outside of quotes, brackets and parentheses.
pub(crate) fn split(s: &str, by: char) -> Vec<String> {
    let (mut out, mut deep, mut quote) = (vec![String::new()], 0, None);
    for c in s.chars() {
        match quote {
            Some(q) if q == c => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '(' || c == '[' => deep += 1,
            None if c == ')' || c == ']' => deep -= 1,
            None if c == by && deep <= 0 => {
                out.push(String::new());
                continue;
            }
            None => {}
        }
        if let Some(l) = out.last_mut() {
            l.push(c);
        }
    }
    out
}

fn cell(s: &str) -> Option<Pos> {
    crate::engine::parse_ref(&split_ref_part(s).1)
}

/// `Sheet1.A1:Sheet1.B9 Sheet1.D4`.
fn read_ranges(s: &str) -> Vec<(Pos, Pos)> {
    split(s, ' ')
        .iter()
        .filter(|r| !r.is_empty())
        .filter_map(|r| {
            let ends = split(r, ':');
            let words: Vec<String> = ends.iter().map(|e| split_ref_part(e).1).collect();
            parse_range(&words.join(":"), MAX_ROWS)
        })
        .collect()
}

/// `between(1,2)` or `cell-content()>5`: what is asked of a cell.
fn read_test(s: &str) -> Option<Test> {
    let s = s.trim();
    let s = s.strip_prefix("of:").unwrap_or(s);
    let s = s.strip_prefix("cell-content()").unwrap_or(s).trim();
    let s = s.strip_prefix("cell-content-").unwrap_or(s);
    let formula = |f: &str| from_openformula(f.trim());
    if let Some((op, is)) = COMPARE.iter().find(|c| s.starts_with(c.0)) {
        let with = s[op.len()..].trim();
        // Some write words in single quotes.
        let word = with.strip_prefix('\'').and_then(|w| w.strip_suffix('\'')).filter(|w| !w.contains(['\'', '.']));
        return Some(Test::Cell(*is, vec![word.map_or_else(|| formula(&format!("={with}")), |w| format!("=\"{}\"", w.replace('"', "\"\"")))]));
    }
    let (name, rest) = s.split_once('(').unwrap_or((s, ""));
    let inner = rest.rsplit_once(')').map_or(rest, |r| r.0);
    let args = || split(inner, ',').iter().map(|f| formula(&format!("={f}"))).collect::<Vec<_>>();
    let count = || inner.trim().parse::<u32>().unwrap_or(10);
    let average = |above, equal| Some(Test::Average { above, equal, spread: 0 });
    match name.trim() {
        "between" | "is-between" => Some(Test::Cell(Is::Between, args())).filter(|t| matches!(t, Test::Cell(_, a) if a.len() == 2)),
        "not-between" | "is-not-between" => Some(Test::Cell(Is::Outside, args())).filter(|t| matches!(t, Test::Cell(_, a) if a.len() == 2)),
        "formula-is" | "is-true-formula" => Some(Test::Formula(formula(&format!("={inner}")))),
        "top-elements" => Some(Test::Top { count: count(), percent: false, low: false }),
        "bottom-elements" => Some(Test::Top { count: count(), percent: false, low: true }),
        "top-percent" => Some(Test::Top { count: count(), percent: true, low: false }),
        "bottom-percent" => Some(Test::Top { count: count(), percent: true, low: true }),
        "above-average" => average(true, false),
        "below-average" => average(false, false),
        "above-equal-average" => average(true, true),
        "below-equal-average" => average(false, true),
        "duplicate" => Some(Test::Repeated(true)),
        "unique" => Some(Test::Repeated(false)),
        "is-error" => Some(Test::Wrong(true)),
        "is-no-error" => Some(Test::Wrong(false)),
        n => WORDS.iter().find(|w| w.0 == n).map(|w| Test::Text(w.1, formula(&format!("={inner}")))),
    }
}

fn read_stop(n: &Node) -> Option<Stop> {
    let kind = n.attribute((NS_CALCEXT, "type"))?;
    let at = MARKS.iter().find(|m| m.0 == kind).map_or(Mark::Number, |m| m.1);
    let raw = n.attribute((NS_CALCEXT, "value")).unwrap_or("").trim();
    let value = match at {
        Mark::Least | Mark::Most | Mark::AutoLeast | Mark::AutoMost => String::new(),
        _ if raw.is_empty() || raw.parse::<f64>().is_ok() => raw.to_string(),
        _ => from_openformula(&format!("={}", raw.trim_start_matches('='))),
    };
    Some(Stop { at, value })
}

/// The rules of a table's own list. `dress`: the look a style name stands for.
pub fn read(table: &Node, dress: &dyn Fn(&str) -> Dress) -> Vec<Rule> {
    let mut out = Vec::new();
    for f in table.children().filter(|n| n.has_tag_name((NS_CALCEXT, "conditional-formats"))).flat_map(|l| l.children().filter(|n| n.has_tag_name((NS_CALCEXT, "conditional-format")))) {
        let ranges = read_ranges(f.attribute((NS_CALCEXT, "target-range-address")).unwrap_or(""));
        if ranges.is_empty() {
            continue;
        }
        for c in f.children().filter(|c| c.is_element()) {
            let get = |name: &str| c.attribute((NS_CALCEXT, name));
            let entries = |name: &'static str| c.children().filter(move |n| n.has_tag_name((NS_CALCEXT, name)));
            let mut rule = Rule { base: corner(&ranges), ranges: ranges.clone(), test: Test::Blank(true), dress: Dress::default(), then: Then::More };
            let styled = |rule: &mut Rule, name: &str| {
                rule.dress = dress(get(name).unwrap_or(""));
                rule.then = Then::Pictures;
            };
            let test = match c.tag_name().name() {
                "condition" => {
                    styled(&mut rule, "apply-style-name");
                    if let Some(p) = get("base-cell-address").and_then(cell) {
                        rule.base = p;
                    }
                    get("value").and_then(read_test)
                }
                "date-is" => {
                    styled(&mut rule, "style");
                    PERIODS.iter().find(|p| Some(p.0) == get("date")).map(|p| Test::Period(p.1.into()))
                }
                "color-scale" => Some(Test::Scale(entries("color-scale-entry").filter_map(|e| Some((read_stop(&e)?, e.attribute((NS_CALCEXT, "color")).and_then(clean_color)?))).collect())),
                "data-bar" => {
                    let mut stops = entries("formatting-entry").chain(entries("data-bar-entry")).filter_map(|e| read_stop(&e));
                    let color = |name: &str| get(name).and_then(clean_color);
                    match (stops.next(), stops.next()) {
                        (Some(from), Some(to)) => Some(Test::Bars(Bars {
                            from,
                            to,
                            color: color("positive-color").unwrap_or_else(|| "#0000ff".into()),
                            negative: color("negative-color"),
                            axis: color("axis-color"),
                            origin: match get("axis-position") {
                                Some("middle") => Origin::Middle,
                                Some("none") => Origin::None,
                                _ => Origin::Auto,
                            },
                            gradient: get("gradient") != Some("false"),
                            values: get("show-value") != Some("false"),
                            lengths: (get("min-length").and_then(|v| v.parse().ok()).unwrap_or(0), get("max-length").and_then(|v| v.parse().ok()).unwrap_or(100)),
                            leftward: get("direction") == Some("right-to-left"),
                        })),
                        _ => None,
                    }
                }
                "icon-set" => Some(Test::Icons(Icons {
                    set: get("icon-set-type").unwrap_or("3Arrows").into(),
                    stops: entries("formatting-entry").filter_map(|e| Some((read_stop(&e)?, e.attribute((NS_CALCEXT, "greater-equal")) != Some("false")))).collect(),
                    reverse: get("reverse") == Some("true"),
                    values: get("show-value") != Some("false"),
                    own: entries("custom-iconset").filter_map(|e| Some((e.attribute((NS_CALCEXT, "custom-iconset-name"))?.to_string(), e.attribute((NS_CALCEXT, "custom-iconset-index"))?.parse().ok()?))).collect(),
                })),
                _ => None,
            };
            if let Some(t) = test {
                rule.test = t;
                out.push(rule);
            }
        }
    }
    out
}

/// The conditions in a file's cell styles, by the style they are in: what is asked, the
/// style it leads to, the cell its formulas are for.
pub fn read_maps<'a>(root: &Node<'a, '_>) -> HashMap<&'a str, Vec<(Test, &'a str, Option<Pos>)>> {
    let mut out: HashMap<&str, Vec<_>> = HashMap::new();
    for m in root.descendants().filter(|n| n.has_tag_name((NS_STYLE, "map"))) {
        let Some(s) = m.parent_element().filter(|p| p.attribute((NS_STYLE, "family")) == Some("table-cell")).and_then(|p| p.attribute((NS_STYLE, "name"))) else { continue };
        let (Some(c), Some(to)) = (m.attribute((NS_STYLE, "condition")).and_then(read_test), m.attribute((NS_STYLE, "apply-style-name"))) else { continue };
        out.entry(s).or_default().push((c, to, m.attribute((NS_STYLE, "base-cell-address")).and_then(cell)));
    }
    out
}

/// The cells of styles with conditions, as few ranges as they are.
#[derive(Default)]
pub struct Mapped<'a>(Vec<(&'a str, Vec<(Pos, Pos)>)>);

impl<'a> Mapped<'a> {
    pub fn add(&mut self, style: &'a str, a: Pos, b: Pos) {
        let i = self.0.iter().position(|m| m.0 == style).unwrap_or_else(|| {
            self.0.push((style, Vec::new()));
            self.0.len() - 1
        });
        let list = &mut self.0[i].1;
        match list.iter_mut().rev().take(64).find(|(c, d)| (c.col, d.col, d.row + 1) == (a.col, b.col, a.row)) {
            Some(r) => r.1.row = b.row,
            None => list.push((a, b)),
        }
    }

    pub fn rules(self, maps: &HashMap<&str, Vec<(Test, &str, Option<Pos>)>>, dress: &dyn Fn(&str) -> Dress) -> Vec<Rule> {
        let of = |(style, ranges): (&str, Vec<(Pos, Pos)>)| -> Vec<Rule> {
            maps.get(style).into_iter().flatten().map(|(test, to, base)| Rule { base: base.unwrap_or(corner(&ranges)), ranges: ranges.clone(), test: test.clone(), dress: dress(to), then: Then::Pictures }).collect()
        };
        self.0.into_iter().flat_map(of).collect()
    }
}

fn formula(f: &str) -> String {
    let f = to_openformula(f);
    xml_escape(f.strip_prefix("of:=").unwrap_or(&f))
}

fn stop_xml(name: &str, s: &Stop, more: &str) -> String {
    let kind = MARKS.iter().find(|m| m.1 == s.at).map_or("number", |m| m.0);
    let value = if s.value.starts_with('=') { format!("={}", formula(&s.value)) } else if s.value.is_empty() { "0".into() } else { s.value.clone() };
    format!("<calcext:{name} calcext:value=\"{value}\" calcext:type=\"{kind}\"{more}/>")
}

/// How many rules more are written for cells that several count for.
const MAX_JOINED: usize = 64;

/// The rules as an .ods needs them: of several that fit a cell only the first one counts
/// there, so those that add to each other get a rule for all of them before them.
fn together(rules: &[Rule]) -> Vec<Rule> {
    let mut out = Vec::new();
    let mut left = MAX_JOINED;
    for (i, r) in rules.iter().enumerate() {
        let mut found: Vec<(usize, Rule, String)> = Vec::new();
        if let Some(t) = asked(r, r.base, true).filter(|_| r.then == Then::More) {
            let mut from = vec![(1, r.clone(), t)];
            for o in &rules[i + 1..] {
                for (n, a, t) in from.clone() {
                    let mut dress = a.dress.clone();
                    dress.under(&o.dress);
                    let ranges: Vec<(Pos, Pos)> = a.ranges.iter().flat_map(|a| o.ranges.iter().filter_map(|b| shared(a, b))).take(MAX_JOINED).collect();
                    if a.then != Then::More || dress == a.dress || ranges.is_empty() || from.len() > 16 {
                        continue;
                    }
                    let base = super::corner(&ranges);
                    let Some(more) = asked(o, base, true) else { continue };
                    let t = moved(&t, a.base, base);
                    let both = format!("{t},{more}");
                    from.push((n + 1, Rule { ranges, base, test: Test::Formula(format!("=AND({both})")), dress, then: o.then }, both));
                }
            }
            found = from.split_off(1);
        }
        // Those with the most in them first.
        found.sort_by_key(|f| std::cmp::Reverse(f.0));
        found.truncate(left);
        left -= found.len();
        out.extend(found.into_iter().map(|f| f.1));
        out.push(r.clone());
    }
    out
}

fn shared(a: &(Pos, Pos), b: &(Pos, Pos)) -> Option<(Pos, Pos)> {
    let p = (Pos { row: a.0.row.max(b.0.row), col: a.0.col.max(b.0.col) }, Pos { row: a.1.row.min(b.1.row), col: a.1.col.min(b.1.col) });
    (p.0.row <= p.1.row && p.0.col <= p.1.col).then_some(p)
}

/// Arguments of a formula written for the cell `from`, for the cell `to`.
fn moved(f: &str, from: Pos, to: Pos) -> String {
    let f = shift_formula(&format!("=AND({f})"), i64::from(to.row) - i64::from(from.row), i64::from(to.col) - i64::from(from.col));
    f.trim_start_matches("=AND(").strip_suffix(')').unwrap_or("").to_string()
}

/// What a rule asks as a condition for the cell `at`, when it can be one; `apart`: numbers
/// are compared with numbers only.
pub(super) fn asked(r: &Rule, at: Pos, apart: bool) -> Option<String> {
    let c = ref_name(r.base);
    let arg = |f: &String| f.strip_prefix('=').filter(|f| f.parse::<f64>().is_err()).map_or_else(|| f.trim_start_matches('=').to_string(), |f| format!("({f})"));
    let f = match &r.test {
        Test::Formula(f) => arg(f),
        Test::Cell(is, f) => {
            let (a, b) = (f.first().map(arg)?, f.get(1).map(arg));
            // Text is more than any number in a formula.
            let number = match apart {
                false => String::new(),
                true if a.parse::<f64>().is_ok() => format!("NOT(ISTEXT({c})),"),
                true => format!("ISTEXT({c})=ISTEXT({a}),"),
            };
            match is {
                Is::Equal => format!("{c}={a}"),
                Is::Other => format!("{c}<>{a}"),
                Is::Less => if apart { format!("AND({number}{c}<{a})") } else { format!("{c}<{a}") },
                Is::More => if apart { format!("AND({number}{c}>{a})") } else { format!("{c}>{a}") },
                Is::AtMost => if apart { format!("AND({number}{c}<={a})") } else { format!("{c}<={a}") },
                Is::AtLeast => if apart { format!("AND({number}{c}>={a})") } else { format!("{c}>={a}") },
                Is::Between => format!("AND({number}{c}>={a},{c}<={})", b?),
                Is::Outside => format!("AND({number}OR({c}<{a},{c}>{}))", b?),
            }
        }
        Test::Text(Words::Has, f) => format!("ISNUMBER(SEARCH({},{c}))", arg(f)),
        Test::Text(Words::HasNot, f) => format!("ISERROR(SEARCH({},{c}))", arg(f)),
        Test::Text(Words::Begins, f) => format!("LEFT({c},LEN({0}))={0}", arg(f)),
        Test::Text(Words::Ends, f) => format!("RIGHT({c},LEN({0}))={0}", arg(f)),
        Test::Blank(yes) => format!("LEN(TRIM({c})){}0", if *yes { "=" } else { ">" }),
        Test::Wrong(yes) => if *yes { format!("ISERROR({c})") } else { format!("NOT(ISERROR({c}))") },
        _ => return None,
    };
    Some(moved(&f, r.base, at))
}

/// Whether a rule keeps pictures or bars of later ones out of a cell: in an .ods they
/// show in every cell they are for.
pub fn stops_pictures(s: &Sheet) -> bool {
    let picture = |r: &Rule| matches!(r.test, Test::Scale(_) | Test::Bars(_) | Test::Icons(_));
    s.rules.iter().enumerate().any(|(i, r)| r.then == Then::Nothing && s.rules[i + 1..].iter().any(|o| picture(o) && r.ranges.iter().any(|a| o.ranges.iter().any(|b| shared(a, b).is_some()))))
}

/// The rules of a sheet as they stand at the end of its table; `style`: the name of the
/// style with a look.
pub fn write(s: &Sheet, style: &mut dyn FnMut(&Dress) -> String) -> String {
    let mut out = String::new();
    let sheet = quote_sheet(&s.name);
    // Rules of the same cells are one element: the first that fits is the only one.
    let mut last: Option<(&[(Pos, Pos)], Then)> = None;
    let rules = together(&s.rules);
    for r in &rules {
        if last != Some((r.ranges.as_slice(), r.then)) || r.then == Then::More {
            if last.is_some() {
                out.push_str("</calcext:conditional-format>");
            }
            let at: Vec<String> = r.ranges.iter().map(|(a, b)| format!("{sheet}.{}:{sheet}.{}", ref_name(*a), ref_name(*b))).collect();
            out.push_str(&format!("<calcext:conditional-format calcext:target-range-address=\"{}\">", xml_escape(&at.join(" "))));
            last = Some((r.ranges.as_slice(), r.then));
        }
        let base = xml_escape(&format!("{sheet}.{}", ref_name(r.base)));
        let cell = format!("[.{}]", ref_name(r.base));
        let value = match &r.test {
            Test::Cell(is @ (Is::Between | Is::Outside), f) => format!("{}({})", if *is == Is::Between { "between" } else { "not-between" }, f.iter().map(|f| formula(f)).collect::<Vec<_>>().join(",")),
            Test::Cell(is, f) => format!("{}{}", xml_escape(COMPARE.iter().find(|c| c.1 == *is).map_or("=", |c| c.0)), f.first().map(|f| formula(f)).unwrap_or_default()),
            Test::Formula(f) => format!("formula-is({})", formula(f)),
            Test::Top { count, percent, low } => format!("{}-{}({count})", if *low { "bottom" } else { "top" }, if *percent { "percent" } else { "elements" }),
            Test::Average { above, equal, spread: 0 } => format!("{}{}-average", if *above { "above" } else { "below" }, if *equal { "-equal" } else { "" }),
            Test::Average { above, equal, spread } => {
                let all: Vec<String> = r.ranges.iter().map(|(a, b)| format!("[.${}${}:.${}${}]", crate::engine::col_name(a.col), a.row, crate::engine::col_name(b.col), b.row)).collect();
                let all = all.join(";");
                format!("formula-is({cell}{}{}AVERAGE({all}){}{spread}*STDEVP({all}))", if *above { "&gt;" } else { "&lt;" }, if *equal { "=" } else { "" }, if *above { "+" } else { "-" })
            }
            Test::Repeated(more) => if *more { "duplicate" } else { "unique" }.into(),
            Test::Wrong(yes) => if *yes { "is-error" } else { "is-no-error" }.into(),
            Test::Blank(yes) => format!("formula-is(LEN(TRIM({cell})){}0)", if *yes { "=" } else { "&gt;" }),
            Test::Text(words, f) => format!("{}({})", WORDS.iter().find(|w| w.1 == *words).map_or("contains-text", |w| w.0), formula(f)),
            Test::Period(p) => {
                let date = PERIODS.iter().find(|x| x.1 == p).map_or("today", |x| x.0);
                out.push_str(&format!("<calcext:date-is calcext:style=\"{}\" calcext:date=\"{date}\"/>", style(&r.dress)));
                continue;
            }
            Test::Scale(stops) => {
                let entries: String = stops.iter().map(|(s, c)| stop_xml("color-scale-entry", s, &format!(" calcext:color=\"{c}\""))).collect();
                out.push_str(&format!("<calcext:color-scale>{entries}</calcext:color-scale>"));
                continue;
            }
            Test::Bars(b) => {
                let mut a = String::new();
                if !b.gradient {
                    a.push_str(" calcext:gradient=\"false\"");
                }
                if !b.values {
                    a.push_str(" calcext:show-value=\"false\"");
                }
                a.push_str(&format!(" calcext:min-length=\"{}\" calcext:max-length=\"{}\"", b.lengths.0, b.lengths.1));
                if b.leftward {
                    a.push_str(" calcext:direction=\"right-to-left\"");
                }
                if let Some(c) = &b.negative {
                    a.push_str(&format!(" calcext:negative-color=\"{c}\""));
                }
                a.push_str(match b.origin {
                    Origin::Auto => "",
                    Origin::Middle => " calcext:axis-position=\"middle\"",
                    Origin::None => " calcext:axis-position=\"none\"",
                });
                let axis = b.axis.as_ref().map(|c| format!(" calcext:axis-color=\"{c}\"")).unwrap_or_default();
                out.push_str(&format!("<calcext:data-bar{a} calcext:positive-color=\"{}\"{axis}>{}{}</calcext:data-bar>", b.color, stop_xml("formatting-entry", &b.from, ""), stop_xml("formatting-entry", &b.to, "")));
                continue;
            }
            Test::Icons(i) => {
                let stops: String = i.stops.iter().map(|(s, with)| stop_xml("formatting-entry", s, if *with { "" } else { " calcext:greater-equal=\"false\"" })).collect();
                let own: String = i.own.iter().map(|(n, k)| format!("<calcext:custom-iconset calcext:custom-iconset-name=\"{}\" calcext:custom-iconset-index=\"{k}\"/>", xml_escape(n))).collect();
                out.push_str(&format!(
                    "<calcext:icon-set calcext:icon-set-type=\"{}\"{}{}{}>{stops}{own}</calcext:icon-set>",
                    xml_escape(&i.set),
                    if i.values { "" } else { " calcext:show-value=\"false\"" },
                    if i.reverse { " calcext:reverse=\"true\"" } else { "" },
                    if i.own.is_empty() { "" } else { " calcext:custom=\"true\"" }
                ));
                continue;
            }
        };
        out.push_str(&format!("<calcext:condition calcext:apply-style-name=\"{}\" calcext:value=\"{value}\" calcext:base-cell-address=\"{base}\"/>", style(&r.dress)));
    }
    if out.is_empty() { out } else { format!("<calcext:conditional-formats>{out}</calcext:conditional-format></calcext:conditional-formats>") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::tests::sample;

    #[test]
    fn rules_that_add_up_still_do() {
        let r = |at: &str, test: Test, dress: Dress| {
            let ranges = vec![crate::engine::parse_range(at, 100).unwrap()];
            Rule { base: ranges[0].0, ranges, test, dress, then: Then::More }
        };
        let mut w = crate::workbook::Workbook { apart: true, ..Default::default() };
        for (k, v) in [("A1", "5"), ("A2", "-5"), ("A3", "text"), ("B2", "7")] {
            w.sheets[0].cells.insert(k.into(), v.into());
        }
        w.sheets[0].rules = vec![
            r("A1:A9", Test::Cell(Is::More, vec!["=0".into()]), Dress { b: Some(true), ..Default::default() }),
            r("A1:B9", Test::Formula("=$A1<>\"\"".into()), Dress { fill: Some("#ff0000".into()), ..Default::default() }),
            r("A2:B4", Test::Formula("=A2<10".into()), Dress { i: Some(true), ..Default::default() }),
        ];
        let back = crate::ods_io::import(&crate::ods_io::export(&w).unwrap()).unwrap();
        let area = (Pos { row: 1, col: 0 }, Pos { row: 9, col: 3 });
        let of = |w: &crate::workbook::Workbook| {
            let v = crate::rules::judge(w, &w.evaluate(), 0, area);
            let mut v: Vec<_> = v.into_iter().map(|(k, v)| (k, v.dress)).filter(|v| v.1 != Dress::default()).collect();
            v.sort_by_key(|v| v.0);
            v
        };
        assert_eq!(of(&w), of(&back));
        assert!(!stops_pictures(&w.sheets[0]));
    }

    #[test]
    fn rules_stay_in_a_file() {
        let w = sample();
        let back = crate::ods_io::import(&crate::ods_io::export(&w).unwrap()).unwrap();
        let (a, b) = (&w.sheets[0].rules, &back.sheets[0].rules);
        assert_eq!(a.len(), b.len());
        for (a, b) in a.iter().zip(b) {
            let blank = matches!(a.test, Test::Blank(_));
            assert!(blank || a.test == b.test, "{a:?} {b:?}");
            assert_eq!((&a.ranges, &a.dress), (&b.ranges, &b.dress));
        }
        let all = (Pos { row: 1, col: 0 }, Pos { row: 9, col: 3 });
        assert_eq!(crate::rules::judge(&w, &w.evaluate(), 0, all), crate::rules::judge(&back, &back.evaluate(), 0, all));
    }

    #[test]
    fn conditions_are_read_in_every_way_they_are_written() {
        let f = |s: &str| read_test(s).unwrap();
        assert_eq!(f("cell-content()='x'"), Test::Cell(Is::Equal, vec!["=\"x\"".into()]));
        assert_eq!(f("cell-content-is-between(1,[.$B$2]+1)"), Test::Cell(Is::Between, vec!["=1".into(), "=$B$2+1".into()]));
        assert_eq!(f("between(MAX([.A1];2),\"a,b\")"), Test::Cell(Is::Between, vec!["=MAX(A1,2)".into(), "=\"a,b\"".into()]));
        assert_eq!(f("is-true-formula([.A1]>2)"), Test::Formula("=A1>2".into()));
        assert_eq!(f("above-average("), Test::Average { above: true, equal: false, spread: 0 });
        assert_eq!(f("not-contains-text(\"a\")"), Test::Text(Words::HasNot, "=\"a\"".into()));
        assert_eq!(read_ranges("'My sheet'.A1:'My sheet'.B3 Sheet2.D4"), vec![(Pos { row: 1, col: 0 }, Pos { row: 3, col: 1 }), (Pos { row: 4, col: 3 }, Pos { row: 4, col: 3 })]);
    }
}
