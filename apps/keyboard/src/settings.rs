//! The settings window: LiteAura's Settings > Keyboard for the on-screen
//! keyboard (the switches, a row per language with its layout switch and its
//! dictionary).

use lite_keyboard_core::languages;
use lite_keyboard_core::layouts::LAYOUTS;
use lite_keyboard_core::prefs::Prefs;
use lite_keyboard_core::store::store;
use lite_ui::anim::Fades;
use lite_ui::app::{Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::button::tool_button;
use lite_ui::canvas::clipped;
use lite_ui::i18n::{t, tf};
use lite_ui::layout::{self, Placed, Pos, Row};
use lite_ui::parts::{self, PageTitle};
use lite_ui::scroll::Scroll;
use lite_ui::top;
use lite_ui::widgets::{switch, SWITCH_H, SWITCH_W};
use lite_ui::{icons, inside, theme, Canvas, Text, Weight, R};

use crate::Keyboard;

const HEADER: f32 = top::H;
/// As the title of a page of Settings.
const TITLE: f32 = 30.0;
const BUTTON: f32 = 30.0;

/// What a row's control does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hit {
    Enabled,
    Suggestions,
    Autocorrect,
    /// The layout switch of a language.
    Layout(&'static str),
    Download(&'static str),
    Delete(&'static str),
}

struct Item {
    title: String,
    desc: String,
    lines: Vec<(usize, usize)>,
    placed: Placed,
    /// The switch and its state; `None` on a row that waits.
    toggle: Hit,
    on: bool,
    dim: bool,
    /// The dictionary's button, left of the switch.
    dictionary: Option<Hit>,
}

pub struct Panel {
    pub id: Id,
    size: (f32, f32),
    title: PageTitle,
    items: Vec<Item>,
    /// Headings and their place, in content coordinates.
    heads: Vec<(f32, &'static str)>,
    credits: Vec<(usize, usize)>,
    credits_y: f32,
    scroll: Scroll,
    fx: Fades<Hit>,
    pub moving: bool,
    pointer: (f32, f32),
}

fn size_label(bytes: u64) -> String {
    let kb = bytes as f64 / 1024.0;
    if kb >= 1024.0 {
        format!("{:.1} MB", kb / 1024.0)
    } else {
        format!("{} KB", kb.round().max(1.0))
    }
}

/// A language's dictionary: what to say about it, and what its button does.
fn dictionary(code: &'static str) -> (String, Option<Hit>) {
    let Some(lang) = languages::find(code) else { return (String::new(), None) };
    let info = store().info(lang);
    match info["state"].as_str().unwrap_or("") {
        "downloading" => (t("settings.keyboard.downloading").into(), None),
        "failed" => (t("settings.keyboard.failed").into(), Some(Hit::Download(code))),
        "installed" => {
            let size = size_label(info["bytes"].as_u64().unwrap_or(0));
            (tf("settings.keyboard.installed", &[("size", &size)]), Some(Hit::Delete(code)))
        }
        _ => (t("settings.keyboard.noDictionary").into(), Some(Hit::Download(code))),
    }
}

impl Panel {
    pub fn open(cx: &mut Cx<Keyboard>) -> Panel {
        let id = cx.open_window(WindowSpec {
            app_id: "lite-keyboard",
            title: t("settings.section.keyboard").to_string(),
            size: (520, 640),
            min_size: (300, 260),
        });
        cx.set_window_controls(id, Some(top::CY));
        Panel {
            id,
            size: (520.0, 640.0),
            title: PageTitle::default(),
            items: Vec::new(),
            heads: Vec::new(),
            credits: Vec::new(),
            credits_y: 0.0,
            scroll: Scroll::default(),
            fx: Fades::default(),
            moving: false,
            pointer: (0.0, 0.0),
        }
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        self.size = (w as f32, h as f32);
    }

    /// Lays the rows out from the settings and the dictionaries as they are.
    pub fn layout(&mut self, text: &Text, prefs: &Prefs, locale: &str) {
        let pad = parts::page_pad(self.size.0);
        let w = self.size.0 - 2.0 * pad;
        self.items.clear();
        self.heads.clear();
        self.title.layout(text, (pad, 8.0, w), TITLE, t("settings.section.keyboard"), "", 0);
        let mut y = (8.0 + self.title.h + 17.6).round();
        self.heads.push((y, "settings.keyboard.virtual"));
        y += layout::HEADING_H;
        let mut add = |y: &mut f32, title: String, desc: String, pos: Pos, toggle: Hit, on: bool, dim: bool, dictionary: Option<Hit>| {
            let mut lines = Vec::new();
            let control = (SWITCH_W + if dictionary.is_some() { BUTTON + 10.0 } else { 0.0 }, BUTTON);
            let placed = layout::place(text, pad, *y, w, &Row { title: &title, desc: &desc, control }, pos, &mut lines);
            *y += placed.r.3;
            self.items.push(Item { title, desc, lines, placed, toggle, on, dim, dictionary });
        };
        add(&mut y, t("settings.keyboard.enabled").into(), String::new(), Pos::Middle, Hit::Enabled, prefs.is_enabled(), false, None);
        add(&mut y, t("settings.keyboard.suggestions").into(), String::new(), Pos::Middle, Hit::Suggestions, prefs.suggestions, false, None);
        add(&mut y, t("settings.keyboard.autocorrect").into(), String::new(), Pos::Last, Hit::Autocorrect, prefs.autocorrect, !prefs.suggestions, None);

        y += layout::GROUP_GAP;
        self.heads.push((y, "settings.keyboard.languages"));
        y += layout::HEADING_H;
        // The ones in use first, then the rest in the catalogue's order.
        let used = prefs.enabled_layouts(locale);
        let is_used = |code: &str| used.iter().any(|c| c == code);
        let (first, rest): (Vec<_>, Vec<_>) = LAYOUTS.iter().partition(|l| is_used(l.code));
        for (i, l) in first.iter().chain(&rest).enumerate() {
            let (desc, button) = dictionary(l.code);
            add(&mut y, l.name.into(), desc, Pos::of(i + 1, LAYOUTS.len() + 1), Hit::Layout(l.code), is_used(l.code), false, button);
        }
        y += 10.0;
        self.credits_y = y;
        text.wrap(t("settings.keyboard.credits"), 12.0, Weight::Regular, w - 8.0, &mut self.credits);
        y += self.credits.len() as f32 * lite_ui::theme::line(16.0) + 30.0;
        self.scroll.layout(y, self.size.1 - HEADER);
    }

    fn view(&self) -> R {
        (0.0, HEADER, self.size.0, (self.size.1 - HEADER).max(0.0))
    }

    /// The controls of a row, on the window.
    fn controls(&self, it: &Item) -> (R, Option<R>) {
        let c = it.placed.control;
        let y = c.1 + HEADER - self.scroll.offset();
        let sw = (c.0 + c.2 - SWITCH_W, y + (c.3 - SWITCH_H) / 2.0, SWITCH_W, SWITCH_H);
        (sw, it.dictionary.map(|_| (c.0 + c.2 - SWITCH_W - 10.0 - BUTTON, y, BUTTON, BUTTON)))
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if !inside(self.view(), x, y) {
            return None;
        }
        self.items.iter().find_map(|it| {
            let (sw, button) = self.controls(it);
            if let Some(b) = button.filter(|b| inside(*b, x, y)) {
                return it.dictionary.filter(|_| inside(b, x, y));
            }
            // A switch alone on its row: the whole row turns it.
            let row = (it.placed.r.0, it.placed.r.1 + HEADER - self.scroll.offset(), it.placed.r.2, it.placed.r.3);
            let target = if it.dictionary.is_none() { row } else { lite_ui::geom::inflate(sw, 8.0) };
            (!it.dim && inside(target, x, y)).then_some(it.toggle)
        })
    }

    pub fn paint(&self, cv: &mut Canvas, text: &mut Text) {
        let th = theme::current();
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        let (w, pad) = (self.size.0, parts::page_pad(self.size.0));
        let view = self.view();
        let off = self.scroll.offset();
        clipped(cv, view, |cv| {
            self.title.paint(cv, text, HEADER - off);
            for &(y, key) in &self.heads {
                layout::heading(cv, text, pad, y + HEADER - off, w - 2.0 * pad, t(key));
            }
            for it in &self.items {
                let mut p = it.placed;
                p.r.1 += HEADER - off;
                p.inner.1 += HEADER - off;
                if !cv.visible(p.r.0, p.r.1, p.r.2, p.r.3) {
                    continue;
                }
                p.control.1 += HEADER - off;
                let row = Row { title: &it.title, desc: &it.desc, control: (p.control.2, p.control.3) };
                let hover = if it.dictionary.is_none() && !it.dim { self.fx.get(it.toggle) } else { 0.0 };
                layout::paint_row(cv, text, &p, &row, &it.lines, hover, 0.0);
                let (sw, button) = self.controls(it);
                switch(cv, sw.0, sw.1, if it.on && !it.dim { 1.0 } else { 0.0 });
                if let (Some(b), Some(hit)) = (button, it.dictionary) {
                    let icon: icons::IconFn = if matches!(hit, Hit::Delete(_)) { icons::trash } else { icons::download };
                    tool_button(cv, b.0 + b.2 / 2.0, b.1 + b.3 / 2.0, BUTTON, icon, th.color("palette.muted"), self.fx.get(hit));
                }
            }
            let mut y = self.credits_y + HEADER - off + 12.0;
            for &(a, b) in &self.credits {
                text.draw(cv, &t("settings.keyboard.credits")[a..b], pad + 4.0, y.round(), 12.0, Weight::Regular, th.color("palette.muted"));
                y += lite_ui::theme::line(16.0);
            }
        });
        self.scroll.paint_bar(cv, view);
    }

    /// Handles the pointer; returns the control that was pressed.
    pub fn pointer(&mut self, cx: &mut Cx<Keyboard>, ev: Pointer) -> Option<Hit> {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.pointer = (x, y);
                let h = self.hit(x, y);
                self.fx.hover(h);
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                let h = self.hit(x, y);
                if h.is_none() && y < HEADER {
                    cx.begin_move(self.id);
                }
                return h;
            }
            Pointer::Scroll { dy } if self.scroll.by(dy) => cx.mark_area(self.id, self.view()),
            _ => {}
        }
        None
    }

    pub fn tick(&mut self, cx: &mut Cx<Keyboard>) {
        let running = self.fx.running();
        self.moving = !running.is_empty() || self.scroll.running();
        if self.scroll.running() {
            cx.mark_area(self.id, self.view());
        }
        for h in running {
            for it in &self.items {
                if it.toggle == h {
                    let r = it.placed.r;
                    cx.mark_area(self.id, (r.0, r.1 + HEADER - self.scroll.offset(), r.2, r.3));
                } else if it.dictionary == Some(h) {
                    if let (_, Some(b)) = self.controls(it) {
                        cx.mark_area(self.id, b);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size_label(10), "1 KB");
        assert_eq!(size_label(301_000), "294 KB");
        assert_eq!(size_label(2_500_000), "2.4 MB");
    }
}
