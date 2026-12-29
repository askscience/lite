//! A question and its answer as two bubbles on the thread ([`crate::thread`]): the
//! question at the right, the answer at the left in Markdown with what the assistant did,
//! a picture, buttons. They stand on the thread itself, or in a frame with the chat's name.
//! Laid out once for a width and then only drawn, so they cost what is seen of them.

use std::rc::Rc;

use crate::canvas::{blend_device, fill_rrect};
use crate::color::{fade, mix, rgba};
use crate::richtext::{self, Block, Colors, Doc, Layout, Opts, Para, Run, NO_OFF};
use crate::text::baseline;
use crate::tiny_skia::{Color, Pixmap};
use crate::{icon, inside, markdown, Canvas, Text, Weight, R};

/// From the edges of a bubble, and of the frame.
const X: f32 = 14.0;
const Y: f32 = 9.0;
const FRAME: f32 = 12.0;
const ROUND: f32 = 19.0;
/// The corner towards who speaks.
const CORNER: f32 = 6.0;
const TEXT: f32 = 16.0;
const SMALL: f32 = 14.0;
const LINE: f32 = 22.0;
const LOW: f32 = 20.0;
const BUTTON: f32 = 36.0;
const PICTURE: f32 = 176.0;
/// Lines of a question that are shown.
const MOST: usize = 14;

/// What the assistant did on the way to the answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub icon: String,
    pub text: String,
    pub failed: bool,
}

/// What a [`Talk`] is made of.
#[derive(Default)]
pub struct Parts<'a> {
    /// The chat's name: the bubbles stand in a frame under it.
    pub title: &'a str,
    pub ask: &'a str,
    /// Markdown.
    pub answer: &'a str,
    pub steps: &'a [Step],
    /// A small line under everything ("in Three days in Lisbon").
    pub below: &'a str,
    /// Buttons, the first one filled.
    pub buttons: &'a [String],
    /// Of [`Talk::picture_size`], with round corners.
    pub picture: Option<Rc<Pixmap>>,
    /// The words to light, as a search found them.
    pub lit: Option<&'a dyn Fn(&str) -> bool>,
    /// The question is still being typed; `hint` stands there before the first letter.
    pub draft: bool,
    pub hint: &'a str,
    /// Nothing is written yet: three dots.
    pub waits: bool,
    /// More is coming: the end stays in sight.
    pub grows: bool,
}

/// A run of text in the colour of what was searched.
#[derive(Debug)]
struct Lit {
    x: f32,
    y: f32,
    size: f32,
    weight: Weight,
    text: String,
}

/// What is under a point of the card.
#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    Button(usize),
    Link(String),
    Picture,
}

#[derive(Debug)]
pub struct Talk {
    pub width: f32,
    pub height: f32,
    code: bool,
    /// It has lines (code, a table) that would be cut at this width.
    pub wide: bool,
    pub grows: bool,
    title: String,
    draft: bool,
    hint: bool,
    ask: Vec<(f32, String)>,
    /// The bubbles of the question and of the answer.
    mine: Option<R>,
    theirs: Option<R>,
    body: Layout,
    heads: Layout,
    body_at: (f32, f32),
    links: Vec<String>,
    lit: Vec<Lit>,
    steps: Vec<(f32, Step)>,
    below: Option<(f32, String)>,
    buttons: Vec<(String, R)>,
    picture: Option<(f32, Rc<Pixmap>)>,
    pub(crate) dots: Option<(f32, f32)>,
    pub(crate) caret: Option<(f32, f32)>,
}

/// Paragraphs closer together than a page's, headings of the size of the text.
fn close(doc: &mut Doc) {
    for b in &mut doc.blocks {
        if let Block::Para { spans, indent, quote, marker } = b {
            let head = spans.iter().any(|s| s.style.heading > 0);
            let item = marker.is_some();
            let runs = spans
                .drain(..)
                .map(|s| {
                    let mut st = s.style;
                    st.heading = if st.heading > 0 { 6 } else { 0 };
                    Run::new(s.text, st, NO_OFF)
                })
                .collect();
            let (top, bottom) = if head { (0.65, 0.05) } else if item { (0.1, 0.15) } else { (0.0, 0.45) };
            *b = Block::Text(Para { runs, left: f32::from(indent.saturating_sub(u8::from(item))) * 1.1, top, bottom, quote: *quote, marker: marker.take(), ..Default::default() });
        }
    }
}

/// A bubble, with the corner of who speaks less round.
fn bubble(cv: &mut Canvas, r: R, mine: bool, color: Color) {
    let round = ROUND.min(r.3 / 2.0);
    fill_rrect(cv, r.0, r.1, r.2, r.3, round, color);
    let x = if mine { r.0 + r.2 - 2.0 * CORNER - round } else { r.0 };
    // As tall as the round corner it covers, and its own.
    fill_rrect(cv, x, r.1 + r.3 - round - CORNER, 2.0 * CORNER + round, round + CORNER, CORNER, color);
}

/// Takes the words to light out of `lay`.
fn light(lay: &mut Layout, text: &Text, wanted: &dyn Fn(&str) -> bool) -> Vec<Lit> {
    let mut out = Vec::new();
    let (base, family) = (lay.base, lay.family);
    for l in &mut lay.lines {
        let mut frags = Vec::with_capacity(l.frags.len());
        for f in l.frags.drain(..) {
            let (size, weight) = (f.size(base), family.weight(&f.style));
            let (mut from, mut x) = (0, f.x);
            for (a, b) in words(&f.text).filter(|&(a, b)| wanted(&f.text[a..b])) {
                let w = text.width(&f.text[from..a], size, weight);
                if a > from {
                    frags.push(richtext::Frag { x, w, text: f.text[from..a].into(), ..f.clone() });
                }
                out.push(Lit { x: x + w, y: l.y + l.base, size, weight, text: f.text[a..b].into() });
                x += w + text.width(&f.text[a..b], size, weight);
                from = b;
            }
            if from < f.text.len() {
                let w = text.width(&f.text[from..], size, weight);
                frags.push(richtext::Frag { x, w, text: f.text[from..].into(), ..f.clone() });
            }
        }
        l.frags = frags;
    }
    out
}

/// Where the words of `s` stand.
fn words(s: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || {
        let a = at + s[at..].find(char::is_alphanumeric)?;
        let b = s[a..].find(|c: char| !c.is_alphanumeric()).map_or(s.len(), |n| a + n);
        at = b;
        Some((a, b))
    })
}

/// The words to light in a line of plain text, from `x` on.
fn light_line(s: &str, x: f32, y: f32, text: &Text, wanted: &dyn Fn(&str) -> bool, out: &mut Vec<Lit>) {
    for (a, b) in words(s).filter(|&(a, b)| wanted(&s[a..b])) {
        out.push(Lit { x: x + text.width(&s[..a], TEXT, Weight::Regular), y, size: TEXT, weight: Weight::Regular, text: s[a..b].into() });
    }
}

impl Talk {
    pub fn new(p: &Parts, width: f32, text: &Text) -> Talk {
        let pad = if p.title.is_empty() { 0.0 } else { FRAME };
        let inner = width - 2.0 * pad;
        let mut y = pad;
        if pad > 0.0 {
            y += 24.0 + 8.0;
        }
        let mut lit = Vec::new();

        // The question.
        let (mut ask, mut mine, mut caret) = (Vec::new(), None, None);
        let hint = p.draft && p.ask.is_empty();
        let words = if hint { p.hint } else { p.ask };
        if !words.is_empty() || p.draft {
            let room = inner * 0.8 - 2.0 * X;
            let mut lines = Vec::new();
            text.wrap(words, TEXT, Weight::Regular, room, &mut lines);
            let all = lines.len();
            // Of a long one the start is shown; while it is typed, the end.
            let from = if p.draft { all.saturating_sub(MOST) } else { 0 };
            let mut shown: Vec<String> = lines[from..].iter().take(MOST).map(|&(a, b)| if p.draft { words[a..b].into() } else { words[a..b].trim_end().into() }).collect();
            if !p.draft && all > MOST {
                shown[MOST - 1].push('…');
            }
            if shown.is_empty() {
                shown.push(String::new());
            }
            let wide = shown.iter().map(|l| text.width(l, TEXT, Weight::Regular)).fold(0.0, f32::max).min(room) + if p.draft { 5.0 } else { 0.0 };
            let b = (pad + inner - wide - 2.0 * X, y, wide + 2.0 * X, shown.len() as f32 * LINE + 2.0 * Y - 2.0);
            y += Y - 1.0;
            for l in shown {
                if let Some(w) = p.lit {
                    light_line(&l, b.0 + X, baseline(y, LINE, TEXT), text, w, &mut lit);
                }
                if p.draft {
                    caret = Some((b.0 + X + if hint { -3.0 } else { text.width(&l, TEXT, Weight::Regular).min(room) + 2.0 }, y + 2.0));
                }
                ask.push((y, l));
                y += LINE;
            }
            y = b.1 + b.3;
            mine = Some(b);
        }

        // The answer.
        let mut doc = markdown::parse(p.answer);
        close(&mut doc);
        let code = doc.blocks.iter().any(|b| matches!(b, Block::Code { .. } | Block::Table { .. }));
        let full = code || p.picture.is_some() || !p.buttons.is_empty();
        let room = if full { inner } else { inner * 0.9 } - 2.0 * X;
        let mut body = richtext::layout_with(&doc, &Opts { lead: 1.36, ..Opts::new(TEXT, room) }, text);
        let wide = doc.blocks.iter().any(|b| match b {
            Block::Code { text: t, .. } => t.lines().take(200).any(|l| text.width(l, richtext::code_size(TEXT), Weight::Mono) > room - 24.0),
            Block::Table { rows, .. } => richtext::table_width(rows, TEXT, text) > room,
            _ => false,
        });
        let plain = !full && doc.blocks.iter().all(|b| matches!(b, Block::Text(_)));
        let mut most = body.lines.iter().flat_map(|l| &l.frags).map(|f| f.x + f.w).fold(0.0, f32::max);
        let (mut steps, mut buttons, mut picture, mut dots, mut theirs) = (Vec::new(), Vec::new(), None, None, None);
        let mut body_at = (pad + X, y);
        if body.height > 0.0 || !p.steps.is_empty() || p.waits || full {
            if mine.is_some() {
                y += 6.0;
            }
            let top = y;
            y += Y;
            // Four of what it did are enough to follow it.
            for s in &p.steps[p.steps.len().saturating_sub(4)..] {
                most = most.max(text.width(&s.text, SMALL, Weight::Regular) + 23.0);
                steps.push((y, s.clone()));
                y += 22.0;
            }
            if !p.steps.is_empty() && body.height > 0.0 {
                y += 4.0;
            }
            body_at.1 = y;
            y += body.height;
            if let Some(w) = p.lit {
                let found = light(&mut body, text, w);
                lit.extend(found.into_iter().map(|l| Lit { x: l.x + body_at.0, y: l.y + body_at.1, ..l }));
            }
            if p.waits {
                y += if steps.is_empty() { 4.0 } else { 6.0 };
                dots = Some((pad + X + 5.0, y + 7.0));
                most = most.max(38.0);
                y += 17.0;
            }
            if let Some(pm) = p.picture.clone() {
                y += 10.0;
                picture = Some((y, pm));
                y += PICTURE + 5.0;
            }
            if !p.buttons.is_empty() {
                y += 8.0;
                let mut x = pad + X;
                for b in p.buttons {
                    let w = (text.width(b, SMALL, Weight::Medium) + 28.0).min(room);
                    if x > pad + X && x + w > pad + X + room {
                        x = pad + X;
                        y += BUTTON + 8.0;
                    }
                    buttons.push((b.clone(), (x, y, w, BUTTON)));
                    x += w + 8.0;
                }
                y += BUTTON + 5.0;
            }
            y += Y;
            let w = if plain { most.min(room) } else { room };
            theirs = Some((pad, top, w + 2.0 * X, y - top));
        }
        let (heads, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut body.lines).into_iter().partition(|l| l.is_heading());
        let heads = Layout { lines: heads, ..body.clone() };
        body.lines = rest;
        let below = (!p.below.is_empty()).then(|| {
            y += if pad > 0.0 { 8.0 } else { 4.0 };
            let at = y;
            y += LOW;
            (at, p.below.to_string())
        });
        y += pad;
        Talk { width, height: y.max(30.0), wide, code, grows: p.grows, title: p.title.into(), draft: p.draft, hint, ask, mine, theirs, body, heads, body_at, links: doc.links, lit, steps, below, buttons, picture, dots, caret }
    }

    /// Whether it stands on the thread as it is, in focus or not.
    pub fn is_open(&self) -> bool {
        self.title.is_empty()
    }

    /// How large a picture is on a card `width` wide.
    pub fn picture_size(width: f32) -> (f32, f32) {
        (width - 2.0 * (X + FRAME), PICTURE)
    }

    /// Paints it with its corner at the canvas's origin.
    pub(crate) fn paint(&self, cv: &mut Canvas, text: &mut Text, color: Color) {
        let (ink, soft, grey) = (rgba(245, 246, 250, 1.0), rgba(169, 188, 236, 1.0), rgba(162, 168, 188, 1.0));
        let blue = rgba(45, 89, 184, 1.0);
        let left = if self.is_open() { 0.0 } else { FRAME };
        if !self.is_open() {
            fill_rrect(cv, 0.0, 0.0, self.width, self.height, 22.0, mix(rgba(16, 18, 25, 1.0), blue, 0.85));
            fill_rrect(cv, 1.5, 1.5, self.width - 3.0, self.height - 3.0, 20.5, rgba(17, 23, 38, 1.0));
            text.draw_fit(cv, &self.title, FRAME + 4.0, baseline(FRAME, 24.0, 17.0), 17.0, Weight::Medium, ink, self.width - 2.0 * FRAME - 8.0);
        }
        if let Some(r) = self.mine {
            if self.draft {
                bubble(cv, r, true, rgba(93, 140, 232, 1.0));
                bubble(cv, (r.0 + 1.5, r.1 + 1.5, r.2 - 3.0, r.3 - 3.0), true, rgba(20, 35, 63, 1.0));
            } else {
                bubble(cv, r, true, blue);
            }
            for (y, l) in &self.ask {
                text.draw_fit(cv, l, r.0 + X, baseline(*y, LINE, TEXT), TEXT, Weight::Regular, if self.hint { rgba(125, 140, 175, 1.0) } else { ink }, r.2 - 2.0 * X + 1.0);
            }
        }
        if let Some(r) = self.theirs {
            bubble(cv, r, false, rgba(29, 37, 54, 1.0));
            for (y, s) in &self.steps {
                let c = if s.failed { rgba(255, 150, 140, 1.0) } else { grey };
                if !s.icon.is_empty() {
                    icon::draw(cv, &s.icon, left + X + 7.5, y + 10.0, 15.0, c);
                }
                text.draw_fit(cv, &s.text, left + X + 23.0, baseline(*y, LOW, SMALL), SMALL, Weight::Regular, c, r.2 - 2.0 * X - 22.0);
            }
            let c = Colors { text: ink, dim: grey, link: color, tint: rgba(255, 255, 255, 0.07), rule: rgba(255, 255, 255, 0.14), quote: fade(color, 0.6) };
            richtext::paint(cv, text, &self.body, self.body_at, &c, |_, _, _| false);
            richtext::paint(cv, text, &self.heads, self.body_at, &Colors { text: rgba(207, 220, 255, 1.0), ..c }, |_, _, _| false);
        }
        for l in &self.lit {
            text.draw(cv, &l.text, l.x, l.y, l.size, l.weight, rgba(255, 211, 110, 1.0));
        }
        if let Some((y, pm)) = &self.picture {
            let at = (cv.dev(left + X), cv.dev(*y));
            blend_device(cv, pm.as_ref().as_ref(), 0, 0, pm.width(), pm.height(), at.0, at.1);
        }
        if let Some((y, s)) = &self.below {
            let (y, c, room) = (baseline(*y, LOW, SMALL), if self.is_open() { grey } else { soft }, self.width - 2.0 * left - 8.0);
            // Under the question alone it stands on its side.
            let x = if self.is_open() && self.theirs.is_none() { self.width - 4.0 - text.width(s, SMALL, Weight::Regular).min(room) } else { left + 4.0 };
            text.draw_fit(cv, s, x, y, SMALL, Weight::Regular, c, room);
        }
        for (i, (name, r)) in self.buttons.iter().enumerate() {
            let (back, on) = if i == 0 { (color, rgba(11, 12, 16, 1.0)) } else { (mix(rgba(29, 37, 54, 1.0), color, 0.22), ink) };
            fill_rrect(cv, r.0, r.1, r.2, r.3, 16.0, back);
            text.draw_fit(cv, name, r.0 + 14.0, baseline(r.1, r.3, SMALL), SMALL, Weight::Medium, on, r.2 - 24.0);
        }
    }

    /// What is at (`x`, `y`) from its corner.
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(i) = self.buttons.iter().position(|(_, r)| inside((r.0, r.1 - 4.0, r.2, r.3 + 8.0), x, y)) {
            return Some(Hit::Button(i));
        }
        if self.picture.as_ref().is_some_and(|p| inside((0.0, p.0, self.width, PICTURE), x, y)) {
            return Some(Hit::Picture);
        }
        [&self.body, &self.heads].into_iter().find_map(|l| match richtext::hit(l, x - self.body_at.0, y - self.body_at.1) {
            Some(richtext::Hit::Link(n)) => self.links.get(n as usize).cloned().map(Hit::Link),
            _ => None,
        })
    }

    /// The names of its buttons (for who presses them without a pointer).
    pub fn buttons(&self) -> impl Iterator<Item = &str> {
        self.buttons.iter().map(|b| b.0.as_str())
    }

    /// Whether the answer has a block of code or a table.
    pub fn has_code(&self) -> bool {
        self.code
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(answer: &str, width: f32, lit: Option<&dyn Fn(&str) -> bool>) -> Talk {
        Talk::new(&Parts { ask: "How do I split it?", answer, lit, buttons: &["Allow".into(), "Do not allow".into()], ..Default::default() }, width, &Text::new())
    }

    #[test]
    fn the_searched_words_are_taken_out_once() {
        let t = talk("Take the tram, the **Tram** 28.", 360.0, Some(&|w| w.eq_ignore_ascii_case("tram")));
        assert_eq!(t.lit.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["tram", "Tram"]);
        assert!(t.body.plain_lines().iter().all(|l| !l.to_lowercase().contains("tram")));
        let plain = talk("Take the tram, the **Tram** 28.", 360.0, None);
        assert_eq!(t.height, plain.height);
    }

    #[test]
    fn a_bubble_is_as_wide_as_its_words() {
        let made = |p: Parts| Talk::new(&p, 358.0, &Text::new());
        let short = made(Parts { ask: "Tram", answer: "Yes.", ..Default::default() });
        assert!(short.mine.unwrap().2 < 80.0 && short.theirs.unwrap().2 < 80.0 && short.is_open());
        assert_eq!(short.mine.unwrap().0 + short.mine.unwrap().2, 358.0);
        // A word being typed has its caret, and no answer yet.
        let draft = made(Parts { draft: true, hint: "Go on", ..Default::default() });
        assert!(draft.theirs.is_none() && draft.caret.is_some());
        let framed = made(Parts { title: "Lisbon", ask: "Tram", answer: "Yes.", ..Default::default() });
        assert!(!framed.is_open() && framed.height > short.height && framed.theirs.unwrap().0 == FRAME);
        // The searched word is lit in the question too.
        let on = |w: &str| w == "Tram";
        assert_eq!(made(Parts { ask: "The Tram", lit: Some(&on), ..Default::default() }).lit.len(), 1);
    }

    #[test]
    fn long_code_asks_for_room() {
        let long = format!("```\n{}\n```", "word ".repeat(16));
        assert!(talk(&long, 360.0, None).wide);
        assert!(!talk(&long, 900.0, None).wide);
        assert!(!talk("Only words, however many of them there are in this answer.", 200.0, None).wide);
    }

    #[test]
    fn buttons_and_links_are_found() {
        let t = talk("See [the map](https://example.org/map).", 360.0, None);
        let r = t.buttons[1].1;
        assert_eq!(t.hit(r.0 + 4.0, r.1 + 4.0), Some(Hit::Button(1)));
        let l = richtext::link_rects(&t.body, 0)[0];
        assert_eq!(t.hit(t.body_at.0 + l.0 + 6.0, t.body_at.1 + l.1 + 4.0), Some(Hit::Link("https://example.org/map".into())));
        assert_eq!(t.hit(X, 2.0), None);
        assert!(t.mine.unwrap().0 > 100.0 && t.theirs.unwrap().0 == 0.0);
        // Three narrow rows rather than names cut away.
        assert!(talk("", 140.0, None).buttons[1].1 .1 > talk("", 140.0, None).buttons[0].1 .1);
    }
}
