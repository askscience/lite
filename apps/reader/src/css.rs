//! Publisher stylesheets as the window applies them: the core's sanitized CSS
//! ([`lite_reader_core::css::sanitize_css`], every selector under
//! `.reader-pub`, classes `bk-`, ids `rd-`) read into rules for the few
//! properties a book page uses: alignment, first-line indent, margins, bold,
//! italic, underline, strike, raised and lowered text, and hidden or block
//! display. Selectors match by tag, class, id, descendant, child, adjacent
//! sibling and `:first-child`; a rule with anything else is skipped.

use lite_ui::richtext::Align;

/// Declarations of one rule (or the cascade of several): `None` is not set.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Decl {
    pub align: Option<Align>,
    /// First-line indent in em.
    pub indent: Option<f32>,
    pub top: Option<f32>,
    pub bottom: Option<f32>,
    pub left: Option<f32>,
    pub right: Option<f32>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    /// -1 lowered, 1 raised, 0 on the baseline.
    pub valign: Option<i8>,
    pub hidden: Option<bool>,
    /// `display: block` on an inline element.
    pub block: Option<bool>,
    pub small_caps: Option<bool>,
}

impl Decl {
    /// `other` over `self`.
    pub fn merge(&mut self, o: &Decl) {
        macro_rules! take {
            ($($f:ident),*) => { $( if o.$f.is_some() { self.$f = o.$f; } )* };
        }
        take!(align, indent, top, bottom, left, right, bold, italic, underline, strike, valign, hidden, block, small_caps);
    }

    pub fn is_empty(&self) -> bool {
        *self == Decl::default()
    }
}

/// What a selector needs to know about an element.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct El {
    pub tag: String,
    pub classes: Vec<String>,
    pub id: Option<String>,
    pub first_child: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Compound {
    tag: Option<String>,
    classes: Vec<String>,
    id: Option<String>,
    first_child: bool,
}

impl Compound {
    fn matches(&self, e: &El) -> bool {
        self.tag.as_ref().is_none_or(|t| *t == e.tag)
            && self.id.as_ref().is_none_or(|i| e.id.as_ref() == Some(i))
            && self.classes.iter().all(|c| e.classes.contains(c))
            && (!self.first_child || e.first_child)
    }

    fn specificity(&self) -> u32 {
        self.id.is_some() as u32 * 10_000 + (self.classes.len() as u32 + self.first_child as u32) * 100 + self.tag.is_some() as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Comb {
    Descendant,
    Child,
    Adjacent,
}

#[derive(Clone, Debug, PartialEq)]
struct Rule {
    /// Right to left: the subject first, then each combinator and the compound before it.
    subject: Compound,
    chain: Vec<(Comb, Compound)>,
    spec: u32,
    decl: Decl,
}

/// The rules of a chapter's stylesheets, in cascade order.
#[derive(Clone, Debug, Default)]
pub struct Sheet {
    rules: Vec<Rule>,
}

/// An element and its context while matching: ancestors (nearest last) and
/// the previous sibling of each level.
pub struct Ctx<'a> {
    pub ancestors: &'a [El],
    /// Previous sibling of the element, then of each ancestor (nearest first).
    pub prev: &'a [Option<El>],
}

impl Sheet {
    #[cfg(test)]
    pub fn parse(css: &str) -> Sheet {
        let mut s = Sheet::default();
        s.add(css);
        s
    }

    /// Adds a stylesheet after the ones already read.
    pub fn add(&mut self, css: &str) {
        let b = css.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let Some(open) = css[i..].find('{').map(|k| i + k) else { break };
            let head = css[i..open].trim();
            let close = matching(b, open);
            let body = &css[open + 1..close.min(css.len())];
            i = close + 1;
            // @media and @supports blocks: their rules are for other readers.
            if head.starts_with('@') {
                continue;
            }
            let decl = declarations(body);
            if decl.is_empty() {
                continue;
            }
            for sel in head.split(',') {
                if let Some((subject, chain)) = selector(sel) {
                    let spec = subject.specificity() + chain.iter().map(|(_, c)| c.specificity()).sum::<u32>();
                    self.rules.push(Rule { subject, chain, spec, decl });
                }
            }
        }
        // A stable sort: equal specificity keeps the source order.
        self.rules.sort_by_key(|r| r.spec);
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// The cascaded declarations for `el` in `ctx`.
    pub fn style(&self, el: &El, ctx: &Ctx<'_>) -> Decl {
        let mut out = Decl::default();
        for r in &self.rules {
            if r.subject.matches(el) && chain_matches(&r.chain, ctx) {
                out.merge(&r.decl);
            }
        }
        out
    }
}

/// Whether the rest of a selector (right to left) matches the context.
fn chain_matches(chain: &[(Comb, Compound)], ctx: &Ctx<'_>) -> bool {
    // `level` counts ancestors used: the element itself is level 0's child.
    let mut depth = ctx.ancestors.len();
    // The sibling to look at for `+`: the element's, then an ancestor's.
    let mut prev_level = 0usize;
    for (comb, c) in chain {
        match comb {
            Comb::Adjacent => match ctx.prev.get(prev_level).and_then(|p| p.as_ref()) {
                Some(p) if c.matches(p) => {}
                _ => return false,
            },
            Comb::Child => {
                if depth == 0 || !c.matches(&ctx.ancestors[depth - 1]) {
                    return false;
                }
                depth -= 1;
                prev_level = ctx.ancestors.len() - depth;
            }
            Comb::Descendant => {
                let mut found = false;
                while depth > 0 {
                    depth -= 1;
                    if c.matches(&ctx.ancestors[depth]) {
                        found = true;
                        break;
                    }
                }
                if !found {
                    return false;
                }
                prev_level = ctx.ancestors.len() - depth;
            }
        }
    }
    true
}

fn matching(b: &[u8], open: usize) -> usize {
    let mut depth = 0usize;
    for (i, &c) in b.iter().enumerate().skip(open) {
        match c {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    b.len()
}

/// A selector as compounds, or `None` when it uses what is not matched here.
fn selector(sel: &str) -> Option<(Compound, Vec<(Comb, Compound)>)> {
    let sel = sel.trim();
    let sel = sel.strip_prefix(lite_reader_core::css::SCOPE).unwrap_or(sel).trim();
    if sel.is_empty() || sel.contains(['[', '~', '*', '(']) {
        return None;
    }
    let spaced = sel.replace('>', " > ").replace('+', " + ");
    // comps[i] and comps[i + 1] are joined by combs[i].
    let mut comps: Vec<Compound> = Vec::new();
    let mut combs: Vec<Comb> = Vec::new();
    let mut pending = Comb::Descendant;
    for tok in spaced.split_whitespace() {
        match tok {
            ">" => pending = Comb::Child,
            "+" => pending = Comb::Adjacent,
            _ => {
                if !comps.is_empty() {
                    combs.push(pending);
                }
                comps.push(compound(tok)?);
                pending = Comb::Descendant;
            }
        }
    }
    let subject = comps.pop()?;
    let chain = comps.into_iter().zip(combs).rev().map(|(c, k)| (k, c)).collect();
    Some((subject, chain))
}

fn compound(tok: &str) -> Option<Compound> {
    let mut c = Compound { tag: None, classes: Vec::new(), id: None, first_child: false };
    let (main, pseudo) = match tok.find(':') {
        Some(i) => (&tok[..i], Some(&tok[i..])),
        None => (tok, None),
    };
    if let Some(p) = pseudo {
        if p == ":first-child" {
            c.first_child = true;
        } else {
            return None;
        }
    }
    let mut cur = String::new();
    let mut kind = 't';
    let flush = |kind: char, cur: &mut String, c: &mut Compound| {
        if cur.is_empty() {
            return;
        }
        let v = std::mem::take(cur);
        match kind {
            '.' => c.classes.push(v),
            '#' => c.id = Some(v),
            _ => c.tag = Some(v.to_ascii_lowercase()),
        }
    };
    for ch in main.chars() {
        if ch == '.' || ch == '#' {
            flush(kind, &mut cur, &mut c);
            kind = ch;
        } else {
            cur.push(ch);
        }
    }
    flush(kind, &mut cur, &mut c);
    Some(c)
}

/// A length in em (16 px to the em, 12 pt).
pub fn length(v: &str) -> Option<f32> {
    let v = v.trim().to_ascii_lowercase();
    if v == "0" || v == "auto" {
        return Some(0.0);
    }
    let num = |s: &str| s.trim().parse::<f32>().ok();
    if let Some(n) = v.strip_suffix("rem").and_then(num) {
        return Some(n);
    }
    if let Some(n) = v.strip_suffix("em").and_then(num) {
        return Some(n);
    }
    if let Some(n) = v.strip_suffix("px").and_then(num) {
        return Some(n / 16.0);
    }
    if let Some(n) = v.strip_suffix("pt").and_then(num) {
        return Some(n / 12.0);
    }
    if let Some(n) = v.strip_suffix('%').and_then(num) {
        // Of the column: about 30 em.
        return Some(n * 0.3);
    }
    if let Some(n) = v.strip_suffix("ex").and_then(num) {
        return Some(n * 0.5);
    }
    num(&v).filter(|n| *n == 0.0)
}

fn declarations(body: &str) -> Decl {
    let mut d = Decl::default();
    for part in body.split(';') {
        let Some((k, v)) = part.split_once(':') else { continue };
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim().trim_end_matches("!important").trim().to_ascii_lowercase();
        match k.as_str() {
            "text-align" => {
                d.align = match v.as_str() {
                    "center" => Some(Align::Center),
                    "right" | "end" => Some(Align::End),
                    "justify" => Some(Align::Justify),
                    "left" | "start" => Some(Align::Start),
                    _ => None,
                }
            }
            "text-indent" => d.indent = length(&v).map(|n| n.clamp(-6.0, 6.0)),
            "margin" | "padding" => {
                let vals: Vec<Option<f32>> = v.split_whitespace().map(length).collect();
                let (t, r, b, l) = match vals.as_slice() {
                    [a] => (*a, *a, *a, *a),
                    [a, b] => (*a, *b, *a, *b),
                    [a, b, c] => (*a, *b, *c, *b),
                    [a, b, c, e, ..] => (*a, *b, *c, *e),
                    _ => (None, None, None, None),
                };
                if k == "margin" {
                    (d.top, d.right, d.bottom, d.left) = (t, r, b, l);
                } else {
                    // Padding adds to the sides only (a box's inside is not drawn).
                    d.left = d.left.or(l.filter(|n| *n > 0.0));
                }
            }
            "margin-top" => d.top = length(&v),
            "margin-bottom" => d.bottom = length(&v),
            "margin-left" | "margin-inline-start" | "padding-left" => d.left = length(&v),
            "margin-right" | "margin-inline-end" => d.right = length(&v),
            "font-weight" => {
                d.bold = match v.as_str() {
                    "bold" | "bolder" => Some(true),
                    "normal" | "lighter" => Some(false),
                    n => n.parse::<u32>().ok().map(|w| w >= 600),
                }
            }
            "font-style" => d.italic = Some(v.starts_with("italic") || v.starts_with("oblique")),
            "font-variant" | "font-variant-caps" => d.small_caps = Some(v.contains("small-caps")),
            "text-decoration" | "text-decoration-line" => {
                if v.contains("underline") {
                    d.underline = Some(true);
                }
                if v.contains("line-through") {
                    d.strike = Some(true);
                }
                if v == "none" {
                    d.underline = Some(false);
                    d.strike = Some(false);
                }
            }
            "vertical-align" => {
                d.valign = match v.as_str() {
                    "super" | "top" | "text-top" => Some(1),
                    "sub" | "bottom" | "text-bottom" => Some(-1),
                    "baseline" | "middle" => Some(0),
                    _ => None,
                }
            }
            "display" => {
                d.hidden = Some(v == "none");
                if v == "block" || v == "list-item" {
                    d.block = Some(true);
                } else if v.starts_with("inline") {
                    d.block = Some(false);
                }
            }
            "visibility" if v == "hidden" => d.hidden = Some(true),
            _ => {}
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(tag: &str, classes: &[&str]) -> El {
        El { tag: tag.into(), classes: classes.iter().map(|s| s.to_string()).collect(), id: None, first_child: false }
    }

    #[test]
    fn rules_cascade_by_specificity_and_order() {
        let s = Sheet::parse(".reader-pub p { text-indent: 1.5em; margin: 0 }\n.reader-pub p.bk-first { text-indent: 0; }\n.reader-pub p { text-align: justify }\n@media amzn-kf8 { .reader-pub p { text-indent: 9em } }");
        let ctx = Ctx { ancestors: &[], prev: &[] };
        let d = s.style(&el("p", &[]), &ctx);
        assert_eq!(d.indent, Some(1.5));
        assert_eq!(d.align, Some(Align::Justify));
        assert_eq!((d.top, d.bottom), (Some(0.0), Some(0.0)));
        let d = s.style(&el("p", &["bk-first"]), &ctx);
        assert_eq!(d.indent, Some(0.0));
    }

    #[test]
    fn combinators_match_their_context() {
        let s = Sheet::parse(".reader-pub h2 + p { text-indent: 0 }\n.reader-pub blockquote p { font-style: italic }\n.reader-pub div.bk-poem > p { text-align: center }\n.reader-pub p:first-child { margin-top: 2em }\n.reader-pub p::first-letter { font-weight: bold }\n.reader-pub a[href] { color: red }");
        let bq = [el("blockquote", &[])];
        let p = el("p", &[]);
        let none = [None, None];
        assert_eq!(s.style(&p, &Ctx { ancestors: &bq, prev: &none }).italic, Some(true));
        assert_eq!(s.style(&p, &Ctx { ancestors: &[], prev: &none }).italic, None);
        let after_h2 = [Some(el("h2", &[]))];
        assert_eq!(s.style(&p, &Ctx { ancestors: &[], prev: &after_h2 }).indent, Some(0.0));
        let poem = [el("div", &["bk-poem"])];
        assert_eq!(s.style(&p, &Ctx { ancestors: &poem, prev: &none }).align, Some(Align::Center));
        let deeper = [el("div", &["bk-poem"]), el("span", &[])];
        assert_eq!(s.style(&p, &Ctx { ancestors: &deeper, prev: &none }).align, None);
        let first = El { first_child: true, ..el("p", &[]) };
        assert_eq!(s.style(&first, &Ctx { ancestors: &[], prev: &none }).top, Some(2.0));
        assert_eq!(s.style(&first, &Ctx { ancestors: &[], prev: &none }).bold, None);
    }

    #[test]
    fn lengths_and_shorthands() {
        assert_eq!(length("1.2em"), Some(1.2));
        assert_eq!(length("24px"), Some(1.5));
        assert_eq!(length("0"), Some(0.0));
        assert_eq!(length("12pt"), Some(1.0));
        assert_eq!(length("wide"), None);
        let d = declarations("margin: 1em 2em; font-weight: 700; display: none; vertical-align: super");
        assert_eq!((d.top, d.right, d.bottom, d.left), (Some(1.0), Some(2.0), Some(1.0), Some(2.0)));
        assert_eq!((d.bold, d.hidden, d.valign), (Some(true), Some(true), Some(1)));
    }
}
