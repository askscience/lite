//! Syntax colours for the rows on screen: the tokenizer's carried state is kept
//! at checkpoints every [`CHECK`] lines, so painting a row costs at most that
//! many lines of catching up, and an edit drops only the checkpoints after
//! it. A jump far into a big file that was never painted above starts from a
//! clean state a little before the rows asked for (a construct open for
//! hundreds of lines may then show plain until the text above is seen), so
//! opening a 5 MB file at its end tokenizes the screen, not the file.
//!
//! [`Deco`] hands lite-ui's code view the spans, the search marks and the
//! flash of lines an outside change touched.

use std::collections::HashMap;

use lite_ui::code::{Buffer, Decor, Mark, Span, SpanStyle};
use lite_ui::color::{fade, mix};
use lite_ui::theme;
use lite_ui::tiny_skia::Color;
use lite_ui::Weight;

use crate::syntax::{self, Tk, Token, CLASSES};

/// Lines between two kept states.
pub const CHECK: usize = 32;
/// The farthest the state is followed exactly from the last one known.
const FAR: usize = 4000;
/// Lines tokenized before a far row, from a clean state.
const LEAD: usize = 200;

pub struct Highlight {
    lang: &'static str,
    /// The state at the start of line `k * CHECK`, known for `k < cp.len()`.
    cp: Vec<String>,
    /// States guessed after a far jump: the start of line `k * CHECK`.
    guess: HashMap<usize, String>,
    /// The state after the last line tokenized, for the next one down.
    last: Option<(usize, String)>,
    /// The state after each line painted lately (to see an edit change the lines below).
    after: HashMap<usize, String>,
    toks: Vec<Token>,
}

impl Highlight {
    pub fn new(lang: &'static str) -> Highlight {
        Highlight { lang, cp: vec![String::new()], guess: HashMap::new(), last: None, after: HashMap::new(), toks: Vec::new() }
    }

    pub fn lang(&self) -> &'static str {
        self.lang
    }

    pub fn set_lang(&mut self, lang: &'static str) {
        *self = Highlight::new(lang);
    }

    pub fn is_plain(&self) -> bool {
        self.lang == "plain"
    }

    /// The text changed from line `line` on.
    pub fn invalidate(&mut self, line: usize) {
        self.cp.truncate(line / CHECK + 1);
        self.guess.retain(|&k, _| k * CHECK <= line);
        self.last = None;
        self.after.retain(|&l, _| l < line);
    }

    /// Everything changed (a reload).
    pub fn reset(&mut self) {
        let lang = self.lang;
        *self = Highlight::new(lang);
    }

    /// Tokenizes `line` from `state`; the state after it.
    fn run(&mut self, buf: &Buffer, line: usize, state: &str) -> String {
        syntax::tokenize_line(buf.line(line), self.lang, state, &mut self.toks)
    }

    /// The state at the start of `line`.
    fn state_at(&mut self, buf: &Buffer, line: usize) -> String {
        if let Some((l, s)) = &self.last {
            if *l + 1 == line {
                return s.clone();
            }
        }
        let k = line / CHECK;
        let known = self.cp.len() - 1;
        let (mut from, mut state, exact) = if k <= known {
            (k * CHECK, self.cp[k].clone(), true)
        } else if (line - known * CHECK) <= FAR {
            (known * CHECK, self.cp[known].clone(), true)
        } else {
            // Far below what is known: a guess near the row.
            match (0..=k).rev().take_while(|&j| j * CHECK + FAR >= line).find_map(|j| self.guess.get(&j).map(|s| (j, s.clone()))) {
                Some((j, s)) => (j * CHECK, s, false),
                None => {
                    let start = line.saturating_sub(LEAD) / CHECK * CHECK;
                    self.guess.insert(start / CHECK, String::new());
                    (start, String::new(), false)
                }
            }
        };
        while from < line {
            state = self.run(buf, from, &state);
            from += 1;
            if from % CHECK == 0 {
                let j = from / CHECK;
                if exact && j == self.cp.len() {
                    self.cp.push(state.clone());
                } else if !exact {
                    self.guess.insert(j, state.clone());
                }
            }
        }
        state
    }

    /// The spans of `line`; remembers the state after it.
    pub fn spans(&mut self, buf: &Buffer, line: usize, out: &mut Vec<Span>) {
        out.clear();
        if self.is_plain() || line >= buf.line_count() {
            return;
        }
        let state = self.state_at(buf, line);
        let next = self.run(buf, line, &state);
        out.extend(self.toks.iter().map(|t| Span { a: t.a as u32, b: t.b as u32, style: t.tk as u8 }));
        if self.after.len() > 512 {
            self.after.clear();
        }
        self.after.insert(line, next.clone());
        self.last = Some((line, next));
    }

    /// After an edit of `line`: whether the state after it changed, so the rows
    /// below need new colours too.
    pub fn changes_below(&mut self, buf: &Buffer, line: usize) -> bool {
        if self.is_plain() || line >= buf.line_count() {
            return false;
        }
        let Some(old) = self.after.get(&line).cloned() else { return false };
        let state = self.state_at(buf, line);
        let next = self.run(buf, line, &state);
        self.last = Some((line, next.clone()));
        next != old
    }
}

/// The search matches of the tab on screen, as sorted byte ranges.
#[derive(Default)]
pub struct Matches {
    pub ranges: Vec<(usize, usize)>,
    pub current: Option<usize>,
}

/// What the code view asks while painting.
pub struct Deco<'a> {
    pub hl: &'a mut Highlight,
    pub matches: Option<&'a Matches>,
    /// Lines `a..=b` flash after an outside change.
    pub flash: Option<(usize, usize)>,
}

impl Decor for Deco<'_> {
    fn spans(&mut self, buf: &Buffer, line: usize, out: &mut Vec<Span>) {
        self.hl.spans(buf, line, out);
    }

    fn marks(&mut self, buf: &Buffer, line: usize, out: &mut Vec<Mark>) {
        out.clear();
        let Some(m) = self.matches else { return };
        if m.ranges.is_empty() {
            return;
        }
        let start = buf.offset(lite_ui::code::Pos::new(line, 0));
        let end = start + buf.line_len(line);
        let th = theme::current();
        let (c, cur) = (th.color("code.match"), th.color("code.match_current"));
        // The first match ending after the line starts.
        let mut i = m.ranges.partition_point(|&(_, b)| b <= start);
        while let Some(&(a, b)) = m.ranges.get(i) {
            if a > end || (a == end && b > a) {
                break;
            }
            let (la, lb) = (a.max(start) - start, b.min(end) - start);
            out.push(Mark { a: la as u32, b: lb.max(la) as u32, color: if m.current == Some(i) { cur } else { c } });
            i += 1;
        }
    }

    fn line_bg(&self, line: usize) -> Option<Color> {
        let (a, b) = self.flash?;
        (a <= line && line <= b).then(|| theme::current().color("code.flash"))
    }
}

/// The span styles for the token classes (LiteAura's `--syn-*`, mixed from
/// the theme's text, accent and muted colours).
pub fn styles() -> Vec<SpanStyle> {
    let th = theme::current();
    let text = th.color("palette.text");
    let accent = th.color("palette.accent");
    let muted = th.color("palette.muted");
    let hex = |r: u8, g: u8, b: u8| Color::from_rgba8(r, g, b, 255);
    // CSS `color-mix(in srgb, c p%, base)`.
    let cm = |c: Color, p: f32, base: Color| mix(base, c, p);
    let kw = cm(accent, 0.30, cm(hex(0xa6, 0x26, 0xa4), 0.65, text));
    let str_ = cm(hex(0x50, 0xa1, 0x4f), 0.70, text);
    let num = cm(hex(0xc1, 0x84, 0x01), 0.72, text);
    let type_ = cm(hex(0x01, 0x84, 0xbc), 0.68, text);
    let func = cm(hex(0x40, 0x78, 0xf2), 0.68, text);
    let konst = cm(hex(0xe4, 0x56, 0x49), 0.68, text);
    let key = cm(hex(0xe4, 0x56, 0x49), 0.58, text);
    let meta = cm(hex(0x98, 0x68, 0x01), 0.60, muted);
    let attr = cm(hex(0xc1, 0x84, 0x01), 0.68, text);
    let var = cm(hex(0xe4, 0x56, 0x49), 0.60, text);
    let ok = fade(hex(0x2f, 0x9e, 0x5f), 0.10);
    let err = fade(th.color("palette.danger"), 0.10);
    let s = |color: Color| SpanStyle { color, weight: Weight::Mono, bg: None, underline: false };
    let bold = |color: Color| SpanStyle { color, weight: Weight::MonoBold, bg: None, underline: false };
    let mut v = vec![s(text); CLASSES];
    let mut set = |tk: Tk, st: SpanStyle| v[tk as usize] = st;
    set(Tk::Kw, s(kw));
    set(Tk::Str, s(str_));
    set(Tk::Num, s(num));
    set(Tk::Com, s(muted));
    set(Tk::Type, s(type_));
    set(Tk::Fn, s(func));
    set(Tk::Const, s(konst));
    set(Tk::Key, s(key));
    set(Tk::Meta, s(meta));
    set(Tk::Tag, s(konst));
    set(Tk::Attr, s(attr));
    set(Tk::Var, s(var));
    set(Tk::Head, bold(kw));
    set(Tk::Strong, bold(text));
    set(Tk::Em, s(text));
    set(Tk::Code, s(str_));
    set(Tk::Link, SpanStyle { underline: true, ..s(key) });
    set(Tk::Ins, SpanStyle { bg: Some(ok), ..s(str_) });
    set(Tk::Del, SpanStyle { bg: Some(err), ..s(konst) });
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classes(hl: &mut Highlight, buf: &Buffer, line: usize) -> Vec<u8> {
        let mut v = Vec::new();
        hl.spans(buf, line, &mut v);
        v.iter().map(|s| s.style).collect()
    }

    #[test]
    fn follows_state_and_edits() {
        let mut text = String::from("/* start\n");
        for _ in 0..100 {
            text.push_str("inside\n");
        }
        text.push_str("end */ let x = 1;\n");
        let buf = Buffer::new(&text);
        let mut hl = Highlight::new("js");
        // A row far down still knows it is in the comment (under FAR lines).
        assert_eq!(classes(&mut hl, &buf, 50), vec![Tk::Com as u8]);
        assert_eq!(classes(&mut hl, &buf, 101)[0], Tk::Com as u8);
        assert!(hl.cp.len() > 3);
        // Closing the comment on line 0 changes everything below.
        let mut buf2 = Buffer::new(&text);
        buf2.replace(lite_ui::code::Pos::new(0, 0), lite_ui::code::Pos::new(0, 2), "//");
        hl.invalidate(0);
        hl.spans(&buf2, 0, &mut Vec::new());
        let mut hl3 = Highlight::new("js");
        hl3.spans(&buf, 0, &mut Vec::new());
        assert!(hl3.changes_below(&buf2, 0));
        assert_eq!(classes(&mut hl, &buf2, 50), Vec::<u8>::new());
    }

    #[test]
    fn far_rows_start_clean() {
        let text = "let a = 1;\n".repeat(20_000);
        let buf = Buffer::new(&text);
        let mut hl = Highlight::new("js");
        let t = std::time::Instant::now();
        assert_eq!(classes(&mut hl, &buf, 19_990)[0], Tk::Kw as u8);
        // Only the lines near the row were read.
        assert!(hl.cp.len() == 1 && !hl.guess.is_empty());
        assert!(t.elapsed().as_millis() < 200);
    }

    #[test]
    fn marks_cover_matches_on_a_line() {
        lite_ui::theme::register(lite_ui::code::THEME);
        let buf = Buffer::new("ab ab\nab\n");
        let m = Matches { ranges: vec![(0, 2), (3, 5), (6, 8)], current: Some(1) };
        let mut hl = Highlight::new("plain");
        let mut d = Deco { hl: &mut hl, matches: Some(&m), flash: Some((1, 1)) };
        let mut out = Vec::new();
        d.marks(&buf, 0, &mut out);
        assert_eq!(out.iter().map(|m| (m.a, m.b)).collect::<Vec<_>>(), vec![(0, 2), (3, 5)]);
        d.marks(&buf, 1, &mut out);
        assert_eq!(out.iter().map(|m| (m.a, m.b)).collect::<Vec<_>>(), vec![(0, 2)]);
        assert!(d.line_bg(1).is_some() && d.line_bg(0).is_none());
    }
}
