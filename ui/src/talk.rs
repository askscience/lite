//! A question and its answer as a card of the thread ([`crate::thread`]): the question
//! small, the answer in Markdown, what the assistant did, a picture, buttons. It is laid
//! out once for a width and then only drawn, so a card as long as it likes costs what is
//! seen of it.

use std::rc::Rc;

use crate::canvas::{blend_device, fill_rrect};
use crate::color::{fade, mix, rgba};
use crate::richtext::{self, Block, Colors, Doc, Layout, Opts, Para, Run, NO_OFF};
use crate::text::baseline;
use crate::tiny_skia::{Color, Pixmap};
use crate::{icon, inside, markdown, Canvas, Text, Weight, R};

/// From the edges of the card.
const X: f32 = 18.0;
const Y: f32 = 15.0;
const ASK: f32 = 14.5;
const SMALL: f32 = 14.0;
const LINE: f32 = 20.0;
const BUTTON: f32 = 36.0;
const PICTURE: f32 = 176.0;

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
    /// The answer is one sentence: larger.
    pub large: bool,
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
    ask: Vec<(f32, String)>,
    body: Layout,
    heads: Layout,
    body_y: f32,
    links: Vec<String>,
    lit: Vec<Lit>,
    steps: Vec<(f32, Step)>,
    below: Option<(f32, String)>,
    buttons: Vec<(String, R)>,
    picture: Option<(f32, Rc<Pixmap>)>,
    pub(crate) dots: Option<(f32, f32)>,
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

impl Talk {
    pub fn new(p: &Parts, width: f32, text: &Text) -> Talk {
        let room = width - 2.0 * X;
        let mut y = Y;
        let mut lines = Vec::new();
        text.wrap(p.ask, ASK, Weight::Regular, room, &mut lines);
        let all = lines.len();
        let mut ask: Vec<(f32, String)> = Vec::new();
        for (i, (a, b)) in lines.into_iter().take(4).enumerate() {
            let more = if i == 3 && all > 4 { "…" } else { "" };
            ask.push((y, format!("{}{more}", p.ask[a..b].trim_end())));
            y += LINE;
        }
        // Four of what it did are enough to follow it.
        let mut steps = Vec::new();
        if !p.steps.is_empty() {
            y += 5.0;
            for s in &p.steps[p.steps.len().saturating_sub(4)..] {
                steps.push((y, s.clone()));
                y += 22.0;
            }
        }
        let mut doc = markdown::parse(p.answer);
        close(&mut doc);
        let base = if p.large { 20.0 } else { 17.0 };
        let mut body = richtext::layout_with(&doc, &Opts { lead: if p.large { 1.3 } else { 1.38 }, ..Opts::new(base, room) }, text);
        let wide = doc.blocks.iter().any(|b| match b {
            Block::Code { text: t, .. } => t.lines().take(200).any(|l| text.width(l, richtext::code_size(base), Weight::Mono) > room - 24.0),
            Block::Table { rows, .. } => richtext::table_width(rows, base, text) > room,
            _ => false,
        });
        let code = doc.blocks.iter().any(|b| matches!(b, Block::Code { .. } | Block::Table { .. }));
        let lit = p.lit.map(|w| light(&mut body, text, w)).unwrap_or_default();
        let (heads, plain): (Vec<_>, Vec<_>) = std::mem::take(&mut body.lines).into_iter().partition(|l| l.is_heading());
        let heads = Layout { lines: heads, ..body.clone() };
        body.lines = plain;
        let body_y = y + 5.0;
        if body.height > 0.0 {
            y = body_y + body.height;
        }
        let mut dots = None;
        if p.waits {
            y += 9.0;
            dots = Some((X + 5.0, y + 7.0));
            y += 16.0;
        }
        let picture = p.picture.clone().map(|pm| {
            y += 10.0;
            let at = y;
            y += PICTURE;
            (at, pm)
        });
        let below = (!p.below.is_empty()).then(|| {
            y += 9.0;
            let at = y;
            y += LINE;
            (at, p.below.to_string())
        });
        let mut buttons = Vec::new();
        if !p.buttons.is_empty() {
            y += 12.0;
            let mut x = X;
            for b in p.buttons {
                let w = (text.width(b, ASK, Weight::Medium) + 28.0).min(room);
                if x > X && x + w > width - X {
                    x = X;
                    y += BUTTON + 8.0;
                }
                buttons.push((b.clone(), (x, y, w, BUTTON)));
                x += w + 8.0;
            }
            y += BUTTON;
        }
        Talk { width, height: (y + Y).max(64.0), wide, code, grows: p.grows, ask, body, heads, body_y, links: doc.links, lit, steps, below, buttons, picture, dots }
    }

    /// How large a picture is on a card `width` wide.
    pub fn picture_size(width: f32) -> (f32, f32) {
        (width - 2.0 * X, PICTURE)
    }

    /// Paints it with its corner at the canvas's origin.
    pub(crate) fn paint(&self, cv: &mut Canvas, text: &mut Text, color: Color) {
        let (ink, soft, grey) = (rgba(245, 246, 250, 1.0), rgba(185, 198, 226, 1.0), rgba(162, 168, 188, 1.0));
        for (y, l) in &self.ask {
            text.draw(cv, l, X, baseline(*y, LINE, ASK), ASK, Weight::Regular, soft);
        }
        for (y, s) in &self.steps {
            let c = if s.failed { rgba(255, 150, 140, 1.0) } else { grey };
            if !s.icon.is_empty() {
                icon::draw(cv, &s.icon, X + 7.5, y + 10.0, 15.0, c);
            }
            text.draw_fit(cv, &s.text, X + 23.0, baseline(*y, LINE, SMALL), SMALL, Weight::Regular, c, self.width - 2.0 * X - 23.0);
        }
        let c = Colors { text: ink, dim: grey, link: color, tint: rgba(255, 255, 255, 0.07), rule: rgba(255, 255, 255, 0.14), quote: fade(color, 0.6) };
        let o = (X, self.body_y);
        richtext::paint(cv, text, &self.body, o, &c, |_, _, _| false);
        richtext::paint(cv, text, &self.heads, o, &Colors { text: rgba(207, 220, 255, 1.0), ..c }, |_, _, _| false);
        for l in &self.lit {
            text.draw(cv, &l.text, o.0 + l.x, o.1 + l.y, l.size, l.weight, rgba(255, 211, 110, 1.0));
        }
        if let Some((y, pm)) = &self.picture {
            let at = (cv.dev(X), cv.dev(*y));
            blend_device(cv, pm.as_ref().as_ref(), 0, 0, pm.width(), pm.height(), at.0, at.1);
        }
        if let Some((y, s)) = &self.below {
            text.draw_fit(cv, s, X, baseline(*y, LINE, SMALL), SMALL, Weight::Regular, rgba(192, 196, 210, 1.0), self.width - 2.0 * X);
        }
        for (i, (name, r)) in self.buttons.iter().enumerate() {
            let (back, on) = if i == 0 { (color, rgba(11, 12, 16, 1.0)) } else { (mix(rgba(22, 25, 34, 1.0), color, 0.26), ink) };
            fill_rrect(cv, r.0, r.1, r.2, r.3, 16.0, back);
            text.draw_fit(cv, name, r.0 + 14.0, baseline(r.1, r.3, ASK), ASK, Weight::Medium, on, r.2 - 24.0);
        }
    }

    /// What is at (`x`, `y`) from its corner.
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(i) = self.buttons.iter().position(|(_, r)| inside((r.0, r.1 - 4.0, r.2, r.3 + 8.0), x, y)) {
            return Some(Hit::Button(i));
        }
        if self.picture.as_ref().is_some_and(|p| inside((X, p.0, self.width - 2.0 * X, PICTURE), x, y)) {
            return Some(Hit::Picture);
        }
        [&self.body, &self.heads].into_iter().find_map(|l| match richtext::hit(l, x - X, y - self.body_y) {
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
        assert_eq!(t.hit(X + l.0 + 6.0, t.body_y + l.1 + 4.0), Some(Hit::Link("https://example.org/map".into())));
        assert_eq!(t.hit(X, 2.0), None);
        // Three narrow rows rather than names cut away.
        assert!(talk("", 140.0, None).buttons[1].1 .1 > talk("", 140.0, None).buttons[0].1 .1);
    }
}
