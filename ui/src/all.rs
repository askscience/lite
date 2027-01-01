//! All the tools of an application in one place, over its board (docs/boards.md): the
//! list it gives the top bar ([`crate::App::window_menu`]), in the same groups. Letters
//! look for one. Nothing an application can do is ever out of reach, however few widgets
//! it shows. [`Loom`](crate::loom::Loom) opens it and sends here what the pointer and the
//! keys do meanwhile.

use crate::app::{Pointer, BTN_LEFT};
use crate::canvas::{clipped, fill_circle, fill_rrect, soft_shadow};
use crate::chrome::{self, MenuEntry};
use crate::color::{fade, rgba};
use crate::keys::code;
use crate::loom::{hex, Look, Skin};
use crate::menu::{Entry, Item};
use crate::text::baseline;
use crate::thread::light;
use crate::geom::inside;
use crate::{access, i18n, icon, Canvas, Text, Weight, R};

/// A row, a column, and around them, in units of the sheet.
const ROW: f32 = 31.0;
const COLUMN: f32 = 244.0;
const PAD: f32 = 20.0;
const HEAD: f32 = 46.0;
const COLUMNS: usize = 4;

#[derive(Clone, Debug)]
enum Line {
    Head(String),
    Tool(Item),
}

/// What came of a touch or a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Did {
    Nothing,
    Close,
    /// The entry with this number.
    Run(u32),
    /// No tool is called so: words for the assistant.
    Say(String),
}

pub struct All {
    groups: Vec<(String, Vec<Item>)>,
    typed: String,
    /// The columns as they stand, and how high the highest is.
    columns: Vec<Vec<Line>>,
    area: R,
    unit: f32,
    hits: Vec<(R, u32)>,
    /// The tool that is pointed at, or chosen with the arrows.
    at: Option<u32>,
    scroll: f32,
    most: f32,
    down: Option<(f32, f32, f32, bool)>,
}

fn flat(rows: Vec<Entry>, out: &mut Vec<Item>) {
    for r in rows {
        match r {
            Entry::Item(i) => out.push(i),
            Entry::Submenu(_, v) => flat(v, out),
            Entry::Heading(_) | Entry::Picture(_) | Entry::Separator => {}
        }
    }
}

/// The groups in at most `n` columns as low as they go; a group stays whole while it can.
fn columns(groups: &[(String, Vec<Item>)], n: usize, most: usize) -> Vec<Vec<Line>> {
    let whole: Vec<Vec<Line>> = groups.iter().map(|(name, v)| std::iter::once(Line::Head(name.clone())).chain(v.iter().cloned().map(Line::Tool)).collect()).collect();
    let all: usize = whole.iter().map(Vec::len).sum();
    let pack = |cap: usize| {
        let mut out: Vec<Vec<Line>> = vec![Vec::new()];
        for g in &whole {
            if !out[out.len() - 1].is_empty() && out[out.len() - 1].len() + g.len() > cap {
                out.push(Vec::new());
            }
            out.last_mut().unwrap().extend(g.iter().cloned());
        }
        out
    };
    let low = whole.iter().map(Vec::len).max().unwrap_or(0).max(all.div_ceil(n));
    if let Some(v) = (low..=all).map(pack).find(|v| v.len() <= n) {
        if v.iter().all(|c| c.len() <= most) {
            return v;
        }
    }
    // Cut where a column ends, never right after a name.
    let cap = (all.div_ceil(n) + 1).max(2);
    let mut out: Vec<Vec<Line>> = vec![Vec::new()];
    for l in whole.into_iter().flatten() {
        let (full, name) = (out[out.len() - 1].len(), matches!(l, Line::Head(_)));
        if out.len() < n && (full >= cap || (name && full + 1 >= cap)) {
            out.push(Vec::new());
        }
        out.last_mut().unwrap().push(l);
    }
    out
}

impl All {
    pub fn new(entries: &[MenuEntry]) -> All {
        let mut groups: Vec<(String, Vec<Item>)> = Vec::new();
        // What belongs to the application itself comes last, with the tools.
        let (own, rest): (Vec<_>, Vec<_>) = chrome::tree(entries, 0).into_iter().partition(|m| m.title == chrome::Title::App);
        for m in rest.into_iter().chain(own) {
            let mut v = Vec::new();
            flat(m.rows, &mut v);
            let name = Some(m.title.label()).filter(|s| !s.is_empty()).unwrap_or_else(|| i18n::t("lite.window.menu.tools").to_string());
            match groups.iter_mut().find(|g| g.0 == name) {
                Some(g) => g.1.extend(v),
                None => groups.push((name, v)),
            }
        }
        All { groups, typed: String::new(), columns: Vec::new(), area: R::default(), unit: 1.0, hits: Vec::new(), at: None, scroll: 0.0, most: 0.0, down: None }
    }

    /// The place of the sheet in `room`, and of the rows in it: what is looked for does not
    /// change how large it is.
    pub fn place(&mut self, room: R, unit: f32) {
        let u = unit;
        let n = (((room.2 - 24.0 * u - 2.0 * PAD * u) / (COLUMN * u)).floor().max(1.0) as usize).min(COLUMNS);
        let most = ((room.3 - 24.0 * u - (HEAD + PAD) * u) / (ROW * u)).floor().max(1.0) as usize;
        let v = columns(&self.groups, n, most);
        let rows = v.iter().map(|c| c.len()).max().unwrap_or(0).clamp(1, most);
        let w = (v.len() as f32 * COLUMN * u).min(room.2 - 24.0 * u - 2.0 * PAD * u) + 2.0 * PAD * u;
        let h = rows as f32 * ROW * u + (HEAD + PAD) * u;
        self.area = ((room.0 + (room.2 - w) / 2.0).round(), (room.1 + (room.3 - h) / 2.0).round(), w, h);
        self.unit = u;
        let word = self.typed.trim().to_lowercase();
        if word.is_empty() {
            self.columns = v;
        } else {
            let found: Vec<(String, Vec<Item>)> = self
                .groups
                .iter()
                .map(|(name, v)| (name.clone(), v.iter().filter(|i| i.label.to_lowercase().contains(&word) || name.to_lowercase().starts_with(&word)).cloned().collect::<Vec<_>>()))
                .filter(|g| !g.1.is_empty())
                .collect();
            self.columns = if found.is_empty() { Vec::new() } else { columns(&found, v.len(), rows) };
        }
        let tall = self.columns.iter().map(|c| c.len()).max().unwrap_or(0);
        self.most = tall.saturating_sub(rows) as f32 * ROW * u;
        self.scroll = self.scroll.clamp(0.0, self.most);
    }

    pub fn area(&self) -> R {
        self.area
    }

    /// The tools that can be used, as they are read: down each column.
    fn free(&self) -> Vec<u32> {
        self.columns.iter().flatten().filter_map(|l| if let Line::Tool(i) = l { (!i.disabled).then_some(i.id) } else { None }).collect()
    }

    fn found(&self, x: f32, y: f32) -> Option<u32> {
        self.hits.iter().find(|h| inside(h.0, x, y)).map(|h| h.1)
    }

    /// A row that is chosen with the keys comes into view.
    fn choose(&mut self, id: u32) {
        self.at = Some(id);
        let u = self.unit;
        let Some(i) = self.columns.iter().find_map(|c| c.iter().position(|l| matches!(l, Line::Tool(t) if t.id == id))) else { return };
        let (y, high) = (i as f32 * ROW * u, self.area.3 - (HEAD + PAD) * u);
        self.scroll = self.scroll.min(y).max(y + ROW * u - high).clamp(0.0, self.most);
    }

    /// What the pointer did, and whether the sheet looks different now.
    pub fn pointer(&mut self, ev: &Pointer) -> (Did, bool) {
        match *ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let was = (self.at, self.scroll);
                if let Some((x0, y0, from, moved)) = &mut self.down {
                    *moved |= (x - *x0).hypot(y - *y0) > 8.0 * self.unit;
                    if *moved {
                        self.scroll = (*from - (y - *y0)).clamp(0.0, self.most);
                    }
                }
                self.at = self.found(x, y);
                (Did::Nothing, was != (self.at, self.scroll))
            }
            Pointer::Leave => (Did::Nothing, self.at.take().is_some()),
            Pointer::Press { x, y, .. } => {
                self.down = Some((x, y, self.scroll, false));
                let was = self.at;
                self.at = self.found(x, y);
                (Did::Nothing, was != self.at)
            }
            Pointer::Release { button, x, y } => {
                let Some((x0, y0, _, moved)) = self.down.take() else { return (Did::Nothing, false) };
                if moved {
                    return (Did::Nothing, false);
                }
                if !inside(self.area, x0, y0) && !inside(self.area, x, y) {
                    return (Did::Close, true);
                }
                match self.found(x, y).filter(|i| button == BTN_LEFT && self.found(x0, y0) == Some(*i)) {
                    Some(i) => (Did::Run(i), true),
                    None => (Did::Nothing, false),
                }
            }
            Pointer::Scroll { dy } => {
                let was = self.scroll;
                self.scroll = (self.scroll + dy).clamp(0.0, self.most);
                (Did::Nothing, was != self.scroll)
            }
        }
    }

    pub fn key(&mut self, k: &crate::Key) -> Did {
        let free = self.free();
        let now = self.at.and_then(|a| free.iter().position(|i| *i == a));
        match k.code {
            code::ESC if self.typed.is_empty() => return Did::Close,
            code::F10 => return Did::Close,
            code::DOWN | code::TAB if !k.shift && !free.is_empty() => self.choose(free[now.map_or(0, |i| (i + 1) % free.len())]),
            code::UP | code::TAB if !free.is_empty() => self.choose(free[now.map_or(free.len() - 1, |i| (i + free.len() - 1) % free.len())]),
            code::ENTER => {
                return match self.at.filter(|_| now.is_some()).or_else(|| free.first().copied().filter(|_| !self.typed.is_empty())) {
                    Some(i) => Did::Run(i),
                    None if self.columns.is_empty() && !self.typed.trim().is_empty() => Did::Say(self.typed.trim().to_string()),
                    None => Did::Nothing,
                }
            }
            _ => {
                match k.code {
                    code::ESC => self.typed.clear(),
                    code::BACKSPACE => drop(self.typed.pop()),
                    _ if k.ctrl || k.alt => return Did::Nothing,
                    _ => match k.text().filter(|c| !c.is_control() && !(c.is_whitespace() && self.typed.is_empty())) {
                        Some(c) => self.typed.push(c),
                        None => return Did::Nothing,
                    },
                }
                (self.at, self.scroll) = (None, 0.0);
            }
        }
        Did::Nothing
    }

    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, look: Look, hue: u32) {
        let (r, u) = (self.area, self.unit);
        self.hits.clear();
        let bright = look == Look::Light;
        let skin = Skin::of(hue, false, look);
        let ground = if bright { crate::tiny_skia::Color::WHITE } else { hex(0x26272d) };
        let (ink, muted, quiet) = (look.ink(), look.muted(), look.quiet());
        soft_shadow(cv, (r.0, r.1, r.2, r.3, 24.0 * u), 40.0 * u, 12.0 * u, rgba(0, 0, 0, if bright { 0.2 } else { 0.5 }));
        fill_rrect(cv, r.0, r.1, r.2, r.3, 24.0 * u, ground);
        access::add(cv, r, || access::Info::new(access::Role::Dialog, i18n::t("lite.loom.all")));
        // What is looked for.
        let (x0, size) = (r.0 + PAD * u, 17.0 * u);
        let base = baseline(r.1 + 6.0 * u, HEAD * u, size);
        if self.typed.is_empty() {
            text.draw_fit(cv, i18n::t("lite.loom.find"), x0 + 8.0 * u, base, size, Weight::Light, quiet, r.2 - 2.0 * PAD * u - 8.0 * u);
        } else {
            text.draw_fit(cv, &self.typed, x0 + 8.0 * u, base, size, Weight::Light, ink, r.2 - 2.0 * PAD * u - 16.0 * u);
            let w = text.width(&self.typed, size, Weight::Light).min(r.2 - 2.0 * PAD * u - 16.0 * u);
            fill_rrect(cv, x0 + 10.0 * u + w, base - size * 0.78, 1.5 * u, size * 0.95, 0.75 * u, look.tone(light()));
        }
        let view = (r.0 + 6.0 * u, r.1 + (HEAD + 4.0) * u, r.2 - 12.0 * u, r.3 - (HEAD + 4.0 + 10.0) * u);
        if self.columns.is_empty() {
            let say = i18n::tf("lite.loom.none", &[("name", &crate::loom::assistant())]);
            text.draw_fit(cv, &say, x0 + 8.0 * u, baseline(view.1, ROW * u, 14.0 * u), 14.0 * u, Weight::Regular, muted, r.2 - 2.0 * PAD * u - 8.0 * u);
            return;
        }
        // A column is as wide as there is room for, no wider than it is made.
        let wide = ((r.2 - 2.0 * PAD * u) / self.columns.len() as f32).min((COLUMN * u).max(r.2 - 2.0 * PAD * u - COLUMN * u * (self.columns.len() as f32 - 1.0)));
        let (row, size) = (ROW * u, 14.0 * u);
        let mut hits = Vec::new();
        clipped(cv, view, |cv| {
            for (c, lines) in self.columns.iter().enumerate() {
                let x = x0 + c as f32 * wide;
                for (i, l) in lines.iter().enumerate() {
                    let y = view.1 + i as f32 * row - self.scroll;
                    if y + row < view.1 || y > view.1 + view.3 {
                        continue;
                    }
                    let it = match l {
                        Line::Head(s) => {
                            text.draw_fit(cv, s, x + 8.0 * u, baseline(y + 3.0 * u, row, 12.5 * u), 12.5 * u, Weight::Regular, skin.accent, wide - 20.0 * u);
                            continue;
                        }
                        Line::Tool(it) => it,
                    };
                    let b = (x, y, wide - 8.0 * u, row - 1.0 * u);
                    let tone = if it.disabled { fade(ink, 0.34) } else { ink };
                    if it.checked {
                        fill_rrect(cv, b.0, b.1, b.2, b.3, 10.0 * u, fade(skin.accent, 0.16));
                    }
                    if self.at == Some(it.id) && !it.disabled {
                        fill_rrect(cv, b.0, b.1, b.2, b.3, 10.0 * u, fade(ink, 0.08));
                    }
                    let mid = y + b.3 / 2.0;
                    match it.icon {
                        Some(name) => drop(icon::draw(cv, name, x + 18.0 * u, mid, 16.0 * u, if it.checked { skin.accent } else { fade(tone, tone.alpha() * 0.8) })),
                        None => fill_circle(cv, x + 18.0 * u, mid, 2.0 * u, fade(tone, tone.alpha() * 0.5)),
                    }
                    let keys = it.keys.as_deref().unwrap_or("");
                    let kw = if keys.is_empty() { 0.0 } else { text.width(keys, 11.5 * u, Weight::Regular).min(96.0 * u) + 10.0 * u };
                    let base = baseline(y, b.3, size);
                    text.draw_fit(cv, &it.label, x + 34.0 * u, base, size, Weight::Regular, tone, b.2 - 42.0 * u - kw);
                    if kw > 0.0 {
                        text.draw_fit(cv, keys, b.0 + b.2 - kw + 2.0 * u, base, 11.5 * u, Weight::Regular, fade(muted, if it.disabled { 0.5 } else { 1.0 }), kw);
                    }
                    access::add(cv, b, || access::Info::button(&it.label).on(it.checked).disabled(it.disabled));
                    if !it.disabled {
                        let top = b.1.max(view.1);
                        hits.push(((b.0, top, b.2, (b.1 + b.3).min(view.1 + view.3) - top), it.id));
                    }
                }
            }
        });
        self.hits = hits;
        if self.most > 0.0 {
            let part = view.3 / (view.3 + self.most);
            let (h, y) = (view.3 * part, view.1 + (view.3 - view.3 * part) * self.scroll / self.most);
            fill_rrect(cv, r.0 + r.2 - 9.0 * u, y, 3.0 * u, h, 1.5 * u, fade(ink, 0.25));
        }
    }

    #[cfg(test)]
    fn names(&self) -> Vec<String> {
        self.columns.iter().flatten().map(|l| match l { Line::Head(s) => format!("# {s}"), Line::Tool(i) => i.label.clone() }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome::{Spot, Title};
    use crate::tiny_skia::Pixmap;

    fn typed(c: char) -> crate::Key {
        crate::Key { code: 0, ch: Some(c), letter: None, ctrl: false, shift: false, alt: false }
    }

    fn named(code: u32) -> crate::Key {
        crate::Key { code, ch: None, ..typed(' ') }
    }

    fn all() -> All {
        chrome::load_strings();
        let mut v = Vec::new();
        for (t, n) in [(Title::File, 9), (Title::Edit, 6), (Title::Format, 18), (Title::View, 4)] {
            v.extend((0..n).map(|i| MenuEntry::action(0, format!("{} {i}", t.label()), Some("ui/plus")).disabled(i == 1).at(Spot::new(t.clone()))));
        }
        All::new(&v)
    }

    fn paint(a: &mut All, w: f32, h: f32) {
        a.place((9.0, 9.0, w - 18.0, h - 40.0), 1.0);
        let mut pm = Pixmap::new(w as u32, h as u32).unwrap();
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, w as u32, h as u32);
        a.paint(&mut cv, &mut Text::new(), Look::Color, 0x49d6c0);
    }

    #[test]
    fn every_tool_is_there_on_every_screen_and_does_what_it_says() {
        for (w, h) in [(1366.0, 768.0), (1024.0, 600.0), (640.0, 400.0), (400.0, 800.0)] {
            let mut a = all();
            paint(&mut a, w, h);
            assert_eq!(a.names().iter().filter(|n| !n.starts_with('#')).count(), 37, "{w}x{h}");
            let mut seen = std::collections::BTreeSet::new();
            loop {
                seen.extend(a.hits.iter().filter(|h| h.0 .3 > 12.0).map(|h| h.1));
                if !a.pointer(&Pointer::Scroll { dy: 60.0 }).1 {
                    break;
                }
                paint(&mut a, w, h);
            }
            // All but the four that cannot be used now.
            assert_eq!(seen.len(), 33, "{w}x{h}");
            let (r, id) = *a.hits.last().unwrap();
            let (x, y) = (r.0 + 5.0, r.1 + r.3 / 2.0);
            a.pointer(&Pointer::Press { button: BTN_LEFT, x, y });
            assert_eq!(a.pointer(&Pointer::Release { button: BTN_LEFT, x, y }).0, Did::Run(id));
            a.pointer(&Pointer::Press { button: BTN_LEFT, x: 1.0, y: 1.0 });
            assert_eq!(a.pointer(&Pointer::Release { button: BTN_LEFT, x: 1.0, y: 1.0 }).0, Did::Close);
        }
    }

    #[test]
    fn an_icon_of_an_application_keeps_its_name() {
        fn own(cv: &mut Canvas, x: f32, y: f32, s: f32, c: crate::tiny_skia::Color) {
            icon::draw(cv, "ui/palette", x, y, s, c);
        }
        assert_eq!(chrome::icon_name(own), Some("ui/palette"));
        assert_eq!(chrome::icon_name(crate::icons::close), Some("ui/close"));
    }

    #[test]
    fn letters_look_for_a_tool_and_what_is_none_goes_to_the_assistant() {
        let mut a = all();
        paint(&mut a, 1366.0, 768.0);
        let word = a.names()[4].clone();
        let area = a.area();
        for c in word.chars() {
            a.key(&typed(c));
        }
        paint(&mut a, 1366.0, 768.0);
        assert!(a.names().contains(&word) && a.names().len() < 12, "{:?}", a.names());
        assert_eq!(a.area(), area);
        assert_eq!(a.key(&named(code::ENTER)), Did::Run(a.free()[0]));
        for c in "zz".chars() {
            a.key(&typed(c));
        }
        paint(&mut a, 1366.0, 768.0);
        assert_eq!(a.key(&named(code::ENTER)), Did::Say(format!("{word}zz")));
        let esc = named(code::ESC);
        assert_eq!(a.key(&esc), Did::Nothing);
        assert_eq!(a.key(&esc), Did::Close);
    }
}
