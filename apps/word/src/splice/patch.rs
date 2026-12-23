//! Changing one element's properties: what the writer would write before and after a
//! change says which children and attributes to touch; the rest of the file's own stays.

use std::collections::HashMap;

use lite_office::xml::{attrs, set_attr, unescape, Xml};

/// The order Word's schema wants properties in.
pub const RPR: &[&str] = &[
    "w:rStyle", "w:rFonts", "w:b", "w:bCs", "w:i", "w:iCs", "w:caps", "w:smallCaps", "w:strike", "w:dstrike", "w:outline", "w:shadow", "w:emboss", "w:imprint", "w:noProof", "w:snapToGrid", "w:vanish", "w:webHidden", "w:color", "w:spacing", "w:w", "w:kern", "w:position", "w:sz", "w:szCs", "w:highlight", "w:u", "w:effect", "w:bdr", "w:shd", "w:fitText", "w:vertAlign", "w:rtl", "w:cs", "w:em", "w:lang", "w:eastAsianLayout", "w:specVanish", "w:oMath", "w14:", "w:rPrChange",
];
pub const PPR: &[&str] = &[
    "w:pStyle", "w:keepNext", "w:keepLines", "w:pageBreakBefore", "w:framePr", "w:widowControl", "w:numPr", "w:suppressLineNumbers", "w:pBdr", "w:shd", "w:tabs", "w:suppressAutoHyphens", "w:kinsoku", "w:wordWrap", "w:overflowPunct", "w:topLinePunct", "w:autoSpaceDE", "w:autoSpaceDN", "w:bidi", "w:adjustRightInd", "w:snapToGrid", "w:spacing", "w:ind", "w:contextualSpacing", "w:mirrorIndents", "w:suppressOverlap", "w:jc", "w:textDirection", "w:textAlignment", "w:textboxTightWrap", "w:outlineLvl", "w:divId", "w:cnfStyle", "w:rPr", "w:sectPr", "w:pPrChange",
];
pub const TBLPR: &[&str] = &["w:tblStyle", "w:tblpPr", "w:tblOverlap", "w:bidiVisual", "w:tblStyleRowBandSize", "w:tblStyleColBandSize", "w:tblW", "w:jc", "w:tblCellSpacing", "w:tblInd", "w:tblBorders", "w:shd", "w:tblLayout", "w:tblCellMar", "w:tblLook", "w:tblCaption", "w:tblDescription", "w:tblPrChange"];
pub const TCPR: &[&str] = &["w:cnfStyle", "w:tcW", "w:gridSpan", "w:hMerge", "w:vMerge", "w:tcBorders", "w:shd", "w:noWrap", "w:tcMar", "w:textDirection", "w:tcFitText", "w:vAlign", "w:hideMark", "w:headers", "w:cellIns", "w:cellDel", "w:cellMerge", "w:tcPrChange"];
pub const TRPR: &[&str] = &["w:cnfStyle", "w:divId", "w:gridBefore", "w:gridAfter", "w:wBefore", "w:wAfter", "w:cantSplit", "w:trHeight", "w:tblHeader", "w:tblCellSpacing", "w:jc", "w:hidden", "w:ins", "w:del", "w:trPrChange"];
pub const SECT: &[&str] = &["w:headerReference", "w:footerReference", "w:footnotePr", "w:endnotePr", "w:type", "w:pgSz", "w:pgMar", "w:paperSrc", "w:pgBorders", "w:lnNumType", "w:pgNumType", "w:cols", "w:formProt", "w:vAlign", "w:noEndnote", "w:titlePg", "w:textDirection", "w:bidi", "w:rtlGutter", "w:docGrid", "w:printerSettings", "w:sectPrChange"];
pub const STYLE: &[&str] = &["w:name", "w:aliases", "w:basedOn", "w:next", "w:link", "w:autoRedefine", "w:hidden", "w:uiPriority", "w:semiHidden", "w:unhideWhenUsed", "w:qFormat", "w:locked", "w:personal", "w:personalCompose", "w:personalReply", "w:rsid", "w:pPr", "w:rPr", "w:tblPr", "w:trPr", "w:tcPr", "w:tblStylePr"];

fn order_of(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "w:rPr" => RPR,
        "w:pPr" => PPR,
        "w:tblPr" => TBLPR,
        "w:tcPr" => TCPR,
        "w:trPr" => TRPR,
        "w:sectPr" => SECT,
        "w:style" => STYLE,
        _ => return None,
    })
}

fn rank(order: &[&str], name: &str) -> usize {
    order.iter().position(|o| *o == name || (o.ends_with(':') && name.starts_with(o))).unwrap_or(order.len())
}

/// The newer names of the left and right sides, and the ones the writer uses.
const SIDES: [(&str, &str); 4] = [("w:start", "w:left"), ("w:end", "w:right"), ("w:startChars", "w:leftChars"), ("w:endChars", "w:rightChars")];

fn usual(name: &str) -> &str {
    SIDES.iter().find(|s| s.0 == name).map_or(name, |s| s.1)
}

/// The element's name and children as written; a name seen before gets its number.
fn kids(xml: &str) -> Vec<(String, String)> {
    let Some(x) = Xml::parse(xml).filter(|x| !x.els.is_empty()) else { return Vec::new() };
    let mut seen: HashMap<&str, usize> = HashMap::new();
    x.children(0)
        .map(|c| {
            let name = usual(x.name(c));
            let n = seen.entry(name).or_default();
            *n += 1;
            (if *n == 1 { name.to_string() } else { format!("{name}#{n}") }, x.whole(c).to_string())
        })
        .collect()
}

fn plain(name: &str) -> &str {
    name.split('#').next().unwrap_or(name)
}

fn start(xml: &str) -> &str {
    &xml[..xml.find('>').map_or(0, |e| e + 1)]
}

/// The file's start tag with the attributes that changed from `was` to `now`.
fn tag(own: &str, was: &str, now: &str) -> String {
    let get = |t: &str| -> Vec<(String, String)> { attrs(t).map(|(k, v, _)| (k.to_string(), unescape(v).into_owned())).collect() };
    let (w, n) = (get(was), get(now));
    let mut out = own.to_string();
    // A side that changes goes by one name only.
    for (alias, name) in SIDES {
        let of = |l: &[(String, String)]| l.iter().find(|a| a.0 == name).map(|a| a.1.clone());
        if of(&w) != of(&n) {
            out = set_attr(&out, alias, None);
        }
    }
    for (k, v) in &n {
        if !w.contains(&(k.clone(), v.clone())) {
            out = set_attr(&out, k, Some(v));
        }
    }
    for (k, _) in &w {
        if !n.iter().any(|(m, _)| m == k) {
            out = set_attr(&out, k, None);
        }
    }
    out
}

/// `own` (an element of the file, or nothing) after the change that takes the writer from
/// `was` to `now`. Empty when nothing is left to say.
pub fn patch(own: &str, was: &str, now: &str) -> String {
    if was == now {
        return own.to_string();
    }
    if own.is_empty() || own == was {
        return now.to_string();
    }
    if now.is_empty() {
        // Everything the writer knew went: only what it never knew stays.
        let known: Vec<String> = kids(was).into_iter().map(|k| k.0).collect();
        let left: Vec<String> = kids(own).into_iter().filter(|(k, _)| !known.contains(k)).map(|k| k.1).collect();
        if left.is_empty() {
            return String::new();
        }
        let name = start(own);
        return format!("{}{}</{}>", open(name), left.concat(), bare(name));
    }
    let (o, w, n) = (kids(own), kids(was), kids(now));
    let name = bare(start(own)).to_string();
    let order = order_of(&name);
    let find = |l: &[(String, String)], k: &str| l.iter().find(|x| x.0 == k).map(|x| x.1.clone());
    let mut out: Vec<(String, String)> = Vec::new();
    for (k, mine) in o {
        match (find(&w, &k), find(&n, &k)) {
            (a, b) if a == b => out.push((k, mine)),
            (_, Some(b)) => {
                let a = find(&w, &k).unwrap_or_default();
                out.push((k, patch(&mine, &a, &b)));
            }
            (Some(_), None) => {}
            (None, None) => out.push((k, mine)),
        }
    }
    for (k, b) in &n {
        if find(&w, k).as_ref() == Some(b) || out.iter().any(|x| x.0 == *k) {
            continue;
        }
        let at = match order {
            Some(l) => {
                let r = rank(l, plain(k));
                out.iter().position(|x| rank(l, plain(&x.0)) > r).unwrap_or(out.len())
            }
            None => out.len(),
        };
        out.insert(at, (k.clone(), b.clone()));
    }
    let t = tag(start(own), start(was), start(now));
    let body: String = out.into_iter().map(|x| x.1).collect();
    if body.is_empty() {
        // Text of its own, such as a field's.
        let own_text = Xml::parse(own).map_or("", |x| if x.els.len() == 1 { x.text(x.inner(0)) } else { "" });
        let now_text = Xml::parse(now).map(|x| if x.els.len() == 1 { x.text(x.inner(0)).to_string() } else { String::new() }).unwrap_or_default();
        let text = if now_text.is_empty() { own_text.to_string() } else { now_text };
        if text.is_empty() {
            return format!("{}/>", open(&t).trim_end_matches('>'));
        }
        return format!("{}{text}</{name}>", open(&t));
    }
    format!("{}{body}</{name}>", open(&t))
}

/// A start tag as one that holds something.
fn open(tag: &str) -> String {
    format!("{}>", tag.trim_end_matches('>').trim_end_matches('/').trim_end())
}

fn bare(tag: &str) -> &str {
    tag.trim_start_matches('<').split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').next().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_changed() {
        let own = r#"<w:rPr><w:rFonts w:ascii="A" w:hint="eastAsia"/><w:lang w:val="it"/><x:odd/></w:rPr>"#;
        // Bold on: in its place, all else kept.
        let p = patch(own, r#"<w:rPr><w:rFonts w:ascii="A"/></w:rPr>"#, r#"<w:rPr><w:rFonts w:ascii="A"/><w:b/></w:rPr>"#);
        assert_eq!(p, r#"<w:rPr><w:rFonts w:ascii="A" w:hint="eastAsia"/><w:b/><w:lang w:val="it"/><x:odd/></w:rPr>"#);
        // Another font: the attribute alone.
        let p = patch(own, r#"<w:rPr><w:rFonts w:ascii="A"/></w:rPr>"#, r#"<w:rPr><w:rFonts w:ascii="B"/></w:rPr>"#);
        assert!(p.contains(r#"w:ascii="B" w:hint="eastAsia""#) && p.contains("x:odd"));
        // No formatting of the writer's left.
        assert_eq!(patch(own, r#"<w:rPr><w:rFonts w:ascii="A"/><w:lang w:val="it"/></w:rPr>"#, ""), "<w:rPr><x:odd/></w:rPr>");
        assert_eq!(patch("", "", "<w:rPr><w:b/></w:rPr>"), "<w:rPr><w:b/></w:rPr>");
        assert_eq!(patch("<w:rPr><w:b/></w:rPr>", "<w:rPr><w:b/></w:rPr>", ""), "");
        // The same side by its other name.
        let own = r#"<w:pPr><w:ind w:hanging="1" w:start="2" w:end="3"/></w:pPr>"#;
        let p = patch(own, r#"<w:pPr><w:ind w:left="2" w:right="3" w:hanging="1"/></w:pPr>"#, r#"<w:pPr><w:ind w:right="3" w:hanging="4" w:left="5"/></w:pPr>"#);
        assert!(p.contains("w:left=\"5\"") && p.contains("w:end=\"3\"") && p.contains("w:hanging=\"4\"") && !p.contains("w:start"), "{p}");
        let p = patch(own, r#"<w:pPr><w:ind w:left="2" w:right="3" w:hanging="1"/></w:pPr>"#, "<w:pPr><w:keepNext/></w:pPr>");
        assert_eq!(p, "<w:pPr><w:keepNext/></w:pPr>");
        // Nested: a section's margins, its header kept.
        let own = r#"<w:pPr><w:sectPr><w:headerReference r:id="rId7"/><w:pgMar w:top="1" w:x="9"/></w:sectPr></w:pPr>"#;
        let p = patch(own, r#"<w:pPr><w:sectPr><w:pgMar w:top="1"/></w:sectPr></w:pPr>"#, r#"<w:pPr><w:sectPr><w:pgMar w:top="2"/><w:cols w:num="2"/></w:sectPr></w:pPr>"#);
        assert_eq!(p, r#"<w:pPr><w:sectPr><w:headerReference r:id="rId7"/><w:pgMar w:top="2" w:x="9"/><w:cols w:num="2"/></w:sectPr></w:pPr>"#);
    }
}
