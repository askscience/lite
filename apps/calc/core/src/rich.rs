//! Cells whose letters do not all look the same. The letters stay as the file has them for
//! as long as the cell says the same; what is typed anew takes the look of what is around it,
//! and a look given to the whole cell wins over that of its letters.

use roxmltree::Node;

use crate::engine::{self, Value};
use crate::setup::Letters;
use crate::workbook::{xml_escape, CellFormat, Sheet};

pub type Run = (String, Letters);

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Rich {
    /// The look the cell had with them.
    pub base: Letters,
    pub runs: Vec<Run>,
}

impl Letters {
    pub fn of(f: &CellFormat) -> Letters {
        Letters { b: f.b, i: f.i, u: f.u, s: f.s, size: f.size, font: f.font.clone(), color: f.color.clone(), raised: 0 }
    }
}

impl Rich {
    /// `None` when every letter looks as the cell does.
    pub fn new(base: Letters, runs: Vec<Run>) -> Option<Rich> {
        let mut out: Vec<Run> = Vec::new();
        for (t, l) in runs.into_iter().filter(|r| !r.0.is_empty()) {
            match out.last_mut().filter(|o| o.1 == l) {
                Some(o) => o.0.push_str(&t),
                None => out.push((t, l)),
            }
        }
        out.iter().any(|r| r.1 != base).then_some(Rich { base, runs: out })
    }

    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.0.as_str()).collect()
    }

    /// The runs in a cell that looks like `now`.
    fn on(&self, now: &Letters) -> Vec<Run> {
        let was = &self.base;
        let one = |l: &Letters| Letters {
            b: if now.b != was.b { now.b } else { l.b },
            i: if now.i != was.i { now.i } else { l.i },
            u: if now.u != was.u { now.u } else { l.u },
            s: if now.s != was.s { now.s } else { l.s },
            size: if now.size != was.size { now.size } else { l.size },
            font: if now.font != was.font { now.font.clone() } else { l.font.clone() },
            color: if now.color != was.color { now.color.clone() } else { l.color.clone() },
            raised: l.raised,
        };
        self.runs.iter().map(|(t, l)| (t.clone(), one(l))).collect()
    }

    /// The runs when the text has become `new`: what is before and after the change keeps its
    /// look, and what is new has that of the letter before it.
    pub fn followed(&self, new: &str) -> Option<Rich> {
        let old: Vec<(char, &Letters)> = self.runs.iter().flat_map(|(t, l)| t.chars().map(move |c| (c, l))).collect();
        let new: Vec<char> = new.chars().collect();
        let head = old.iter().zip(&new).take_while(|(a, b)| a.0 == **b).count();
        let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a.0 == **b).count();
        // Nothing is left of what was there.
        if head + tail == 0 {
            return None;
        }
        let end = new.len() - tail;
        let look = |i: usize| -> &Letters {
            if i < head {
                old[i].1
            } else if i >= end {
                old[old.len() - (new.len() - i)].1
            } else if head > 0 {
                old[head - 1].1
            } else {
                old[old.len() - tail].1
            }
        };
        Rich::new(self.base.clone(), new.iter().enumerate().map(|(i, c)| (c.to_string(), look(i).clone())).collect())
    }
}

impl Sheet {
    /// The letters of a cell when they do not all look the same.
    pub fn letters(&self, key: &str) -> Option<Vec<Run>> {
        let r = self.rich_at(key)?;
        let now = self.look(key).map(Letters::of).unwrap_or_default();
        Some(r.on(&now)).filter(|l| l.iter().any(|r| r.1 != now))
    }

    fn rich_at(&self, key: &str) -> Option<&Rich> {
        let list = self.rich.get(key)?;
        let raw = self.cells.get(key).filter(|r| !r.starts_with('='))?;
        let Value::Text(t) = engine::parse_value(raw) else { return None };
        list.iter().find(|r| r.text() == t)
    }

    /// Before the cell says `new`: its letters go on looking as they do. What they were stays
    /// known, for when that is undone.
    pub fn retype(&mut self, key: &str, new: &str) {
        let Some(r) = self.rich_at(key).filter(|_| !new.starts_with('=')) else { return };
        let Value::Text(t) = engine::parse_value(new) else { return };
        if let Some(r) = r.followed(&t).filter(|n| !self.rich[key].iter().any(|r| r.text() == n.text())) {
            self.rich.entry(key.into()).or_default().push(r);
        }
    }

    /// Notes the runs read for a cell whose value is set by now.
    pub fn enrich(&mut self, key: &str, base: Letters, runs: Vec<Run>) {
        if let Some(r) = Rich::new(base, runs) {
            self.rich.insert(key.into(), vec![r]);
            if self.rich_at(key).is_none() {
                self.rich.remove(key);
            }
        }
    }
}

// ---------- .xlsx ----------

/// The runs of an `si` or `is` element; `None` in place of a look: the cell's.
pub(crate) fn read_xlsx(n: &Node, font: &dyn Fn(&Node) -> CellFormat) -> Vec<(String, Option<Letters>)> {
    use crate::xlsx::{attr, child, children, NS_MAIN};
    children(n, NS_MAIN, "r")
        .map(|r| {
            let text = child(&r, NS_MAIN, "t").and_then(|t| t.text()).unwrap_or("").to_string();
            let look = child(&r, NS_MAIN, "rPr").map(|p| {
                let mut l = Letters::of(&font(&p));
                l.raised = match child(&p, NS_MAIN, "vertAlign").and_then(|v| attr(&v, "val")) {
                    Some("superscript") => 1,
                    Some("subscript") => -1,
                    _ => 0,
                };
                l
            });
            (text, look)
        })
        .collect()
}

/// Runs as the content of an `is` element. `own`: the workbook's font.
pub fn xlsx(runs: &[Run], own: &(String, f32), pre: &str) -> String {
    let mut out = String::new();
    for (t, l) in runs {
        let mut p = String::new();
        for (on, n) in [(l.b, "b"), (l.i, "i"), (l.s, "strike"), (l.u, "u")] {
            if on {
                p.push_str(&format!("<{pre}{n}/>"));
            }
        }
        if l.raised != 0 {
            p.push_str(&format!("<{pre}vertAlign val=\"{}\"/>", if l.raised > 0 { "superscript" } else { "subscript" }));
        }
        p.push_str(&format!("<{pre}sz val=\"{}\"/>", l.size.unwrap_or(own.1)));
        if let Some(c) = &l.color {
            p.push_str(&format!("<{pre}color rgb=\"FF{}\"/>", c.trim_start_matches('#').to_uppercase()));
        }
        p.push_str(&format!("<{pre}rFont val=\"{}\"/>", xml_escape(l.font.as_deref().unwrap_or(&own.0))));
        let t: String = t.chars().filter(|c| *c >= ' ' || matches!(c, '\n' | '\t')).collect();
        out.push_str(&format!("<{pre}r><{pre}rPr>{p}</{pre}rPr><{pre}t xml:space=\"preserve\">{}</{pre}t></{pre}r>", xml_escape(&t)));
    }
    out
}

// ---------- .ods ----------

/// The text style of a run in a cell that looks like `base`: only what is not as in the cell.
pub fn css(l: &Letters, base: &Letters, own: &(String, f32)) -> String {
    let mut a = String::new();
    for (now, was, k, yes, no) in [(l.b, base.b, "fo:font-weight", "bold", "normal"), (l.i, base.i, "fo:font-style", "italic", "normal"), (l.u, base.u, "style:text-underline-style", "solid", "none"), (l.s, base.s, "style:text-line-through-style", "solid", "none")] {
        if now != was {
            a.push_str(&format!(" {k}=\"{}\"", if now { yes } else { no }));
        }
    }
    if l.size != base.size {
        a.push_str(&format!(" fo:font-size=\"{}pt\"", l.size.unwrap_or(own.1)));
    }
    if l.font != base.font {
        a.push_str(&format!(" fo:font-family=\"{}\"", xml_escape(&format!("'{}'", l.font.as_deref().unwrap_or(&own.0)))));
    }
    if l.color != base.color {
        a.push_str(&format!(" fo:color=\"{}\"", l.color.as_deref().unwrap_or("#000000")));
    }
    if l.raised != 0 {
        a.push_str(&format!(" style:text-position=\"{} 58%\"", if l.raised > 0 { "super" } else { "sub" }));
    }
    a
}

/// Runs as the paragraphs of a cell; `style` names the text style with these attributes.
pub fn ods(runs: &[Run], base: &Letters, own: &(String, f32), style: &mut dyn FnMut(&str) -> String) -> String {
    let whole: String = runs.iter().map(|r| r.0.as_str()).collect();
    let (mut out, mut at) = (String::from("<text:p>"), 0);
    // Spaces at the ends of a run would be taken together with those around it.
    let spaced = |t: &str, before: bool, after: bool| {
        let s = crate::ods_io::spaced(t);
        let s = if before { s.strip_prefix("<text:s/>").map(|r| format!(" {r}")).unwrap_or(s) } else { s };
        if after { s.strip_suffix("<text:s/>").map(|r| format!("{r} ")).unwrap_or(s) } else { s }
    };
    for (t, l) in runs {
        let css = css(l, base, own);
        let name = (!css.is_empty()).then(|| style(&css));
        for (i, line) in t.split('\n').enumerate() {
            if i > 0 {
                out.push_str("</text:p><text:p>");
                at += 1;
            }
            let end = at + line.len();
            let solid = |c: Option<char>| c.is_some_and(|c| !c.is_whitespace());
            let one = line.starts_with(' ') && !line.starts_with("  ") && line.len() > 1;
            let last = line.ends_with(' ') && !line.ends_with("  ") && line.len() > 1;
            let xml = spaced(line, one && solid(whole[..at].chars().next_back()), last && solid(whole[end..].chars().next()));
            at = end;
            match &name {
                Some(n) if !xml.is_empty() => out.push_str(&format!("<text:span text:style-name=\"{n}\">{xml}</text:span>")),
                _ => out.push_str(&xml),
            }
        }
    }
    out + "</text:p>"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbook::Workbook;

    fn red() -> Letters {
        Letters { color: Some("#ff0000".into()), ..Default::default() }
    }

    #[test]
    fn letters_go_to_both_formats() {
        let mut wb = Workbook::default();
        let s = &mut wb.sheets[0];
        let bold = Letters { b: true, ..Default::default() };
        s.cells.insert("A1".into(), "one two\n three & 2 ".into());
        s.formats.insert("A1".into(), CellFormat { b: true, ..Default::default() }.into());
        let runs: Vec<Run> = vec![("one ".into(), bold.clone()), ("two\n ".into(), red()), ("three &".into(), Letters { size: Some(20.0), font: Some("Courier New".into()), u: true, i: true, s: true, ..Default::default() }), (" 2 ".into(), Letters { raised: 1, ..bold.clone() })];
        s.enrich("A1", bold, runs.clone());
        assert_eq!(s.letters("A1").unwrap(), runs);
        let x = crate::xlsx::import(&crate::xlsx::export(&wb).unwrap()).unwrap();
        assert_eq!(x.sheets[0].letters("A1").unwrap(), runs);
        let o = crate::ods_io::import(&crate::ods_io::export(&x).unwrap()).unwrap();
        assert_eq!(o.sheets[0].cells["A1"], wb.sheets[0].cells["A1"]);
        assert_eq!(o.sheets[0].letters("A1").unwrap(), runs);
    }

    #[test]
    fn letters_follow_what_is_typed() {
        let mut s = Sheet::default();
        s.cells.insert("A1".into(), "red black".into());
        s.enrich("A1", Letters::default(), vec![("red".into(), red()), (" black".into(), Letters::default())]);
        s.retype("A1", "redder black");
        s.cells.insert("A1".into(), "redder black".into());
        assert_eq!(s.letters("A1").unwrap()[0], ("redder".to_string(), red()));
        // Undone, and a look for the whole cell.
        s.cells.insert("A1".into(), "red black".into());
        assert_eq!(s.letters("A1").unwrap()[0].0, "red");
        s.formats.insert("A1".into(), CellFormat { color: Some("#0000ff".into()), ..Default::default() }.into());
        assert_eq!(s.letters("A1"), None);
        s.formats.insert("A1".into(), CellFormat { b: true, ..Default::default() }.into());
        assert!(s.letters("A1").unwrap().iter().all(|r| r.1.b));
        s.cells.insert("A1".into(), "other".into());
        assert_eq!(s.letters("A1"), None);
    }
}
