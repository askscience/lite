//! lite-theme: the theme editor.
//!
//! Picks a theme, changes any key of it (colors, sizes, switches) and saves the
//! result as a new theme. Every change is written to `~/.config/lite/theme.json`
//! (a few times a second at most while dragging); all the Lite apps watch that file
//! and repaint at once, so the whole desktop is the preview.
//!
//! Pages: the theme list, then one page per section of keys (`palette`, `style`,
//! `bar`...), in the order the apps register them.
//!
//! `lite-theme open|close|toggle` controls the running panel (or starts it open).

mod labels;

use std::time::{Duration, Instant};

use lite_core::overlay::Overlay;
use lite_core::theme::c;
use lite_core::bus;
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::button::IconButton;
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect};
use lite_ui::data;
use lite_ui::feedback::Tone;
use lite_ui::field::{FieldEvent, TextField};
use lite_ui::panes::{Frame, PaneStack};
use lite_ui::parts::{self, PageTitle};
use lite_ui::picker::ColorPicker;
use lite_ui::scroll::Scroll;
use lite_ui::sidecolumn::SideColumn;
use lite_ui::text::FxMap;
use lite_ui::theme::{self, Entry, Kind, Theme, ThemeInfo};
use lite_ui::tiny_skia::Color;
use lite_ui::access::Role;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::compact::Action;
use lite_ui::{i18n, icon, icons, inside, keys, overlaps, widgets, Canvas, Key, Text, Weight, R};
use serde_json::Value;

/// Shortest time between two writes of the theme file while dragging.
const WRITE_EVERY: Duration = Duration::from_millis(90);
/// The sections' width beside a page, as in Settings.
const NAV_W: f32 = 220.0;
/// The widest a page's rows grow.
const COLUMN: f32 = 572.0;
/// A page's title: from the top of its scrolled part, its size, the space under it.
const TITLE_TOP: f32 = 16.0;
const TITLE: f32 = 30.0;
const TITLE_GAP: f32 = 17.6;
/// Between the rows of the keys.
const ROW_GAP: f32 = 2.0;
/// From the edges of the card of the keys to its rows.
const CARD: f32 = 6.0;
/// Under this width the color editor has its fields below the picker.
const EDITOR_MIN: f32 = 400.0;
const ROW_H: f32 = 44.0;
const PICKER_W: f32 = 220.0;
const SQUARE_H: f32 = 110.0;
const THEME_W: f32 = 150.0;
const THEME_H: f32 = 116.0;

/// The two halves of the panel; one at a time in a narrow one.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Pane {
    Sections,
    Keys,
}

/// What a point of the panel does when clicked.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Close,
    Back,
    ResetAll,
    Nav(usize),
    Theme(usize),
    Delete(usize),
    Name,
    SaveAs,
    /// A key row (index in the page's keys).
    Row(usize),
    Slider(usize),
    Reset(usize),
    Picker,
    Hex,
    /// A palette color to refer to.
    Ref(usize),
}

struct View {
    text: Text,
    /// Section names, in schema order. Page 0 is the theme list, page i is section i - 1.
    sections: Vec<&'static str>,
    page: usize,
    themes: Vec<(ThemeInfo, Theme)>,
    /// Theme the user's file extends, and the keys it sets.
    base: String,
    values: FxMap<String, Value>,
    /// The color key whose editor is open.
    open_key: Option<&'static str>,
    picker: ColorPicker,
    hex: TextField,
    hex_bad: bool,
    name: TextField,
    /// The top of the panel: Back, the open page's name once it is scrolled away.
    top: Top<Hit>,
    title: PageTitle,
    scroll: Scroll,
    /// The column of sections.
    side: SideColumn,
    stack: PaneStack<Pane>,
    fx: Fades<Hit>,
    /// Hits of the fixed frame, of the sections (valid inside `side`) and of the
    /// scrolled content (valid inside `content`).
    hits: Vec<(R, Hit)>,
    nav_hits: Vec<(R, Hit)>,
    content_hits: Vec<(R, Hit)>,
    /// The content hits of the paint before (`lite_ui::geom::keep_hits`).
    prev_content_hits: Vec<(R, Hit)>,
    /// Slider tracks by row: (row, x0, x1).
    tracks: Vec<(usize, f32, f32)>,
    panel: Option<R>,
    content: R,
    /// What the pressed button drags.
    drag: Option<Hit>,
    pointer: (f32, f32),
    pending: bool,
    last_write: Instant,
    toast: Option<(&'static str, Instant)>,
}

fn sections() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for e in theme::entries() {
        let s = e.section();
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

fn spec_text(v: &Value, kind: Kind) -> String {
    match (v, kind) {
        (Value::String(s), _) => s.clone(),
        (Value::Bool(b), _) => b.to_string(),
        (Value::Number(x), Kind::Number { step, .. }) => num_text(x.as_f64().unwrap_or(0.0) as f32, step),
        (v, _) => v.to_string(),
    }
}

fn num_text(v: f32, step: f32) -> String {
    if step >= 1.0 {
        format!("{v:.0}")
    } else {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn num_value(v: f32) -> Value {
    let v = (v as f64 * 1000.0).round() / 1000.0;
    if v.fract() == 0.0 {
        Value::from(v as i64)
    } else {
        serde_json::Number::from_f64(v).map(Value::Number).unwrap_or(Value::Null)
    }
}

/// The palette keys (`palette.accent`...), which other colors can refer to.
fn palette_keys() -> Vec<&'static str> {
    theme::entries().into_iter().filter(|e| e.section() == "palette" && e.kind == Kind::Color).map(|e| e.key).collect()
}

/// Where the hex field and the palette of the color editor start, from its picker, and
/// their width, in a page `w` wide: beside the picker, or under it.
fn editor_fields(w: f32) -> (f32, f32, f32) {
    if w < EDITOR_MIN {
        (0.0, ColorPicker::height(SQUARE_H) + 16.0, w - 24.0)
    } else {
        (PICKER_W + 22.0, 0.0, w - 24.0 - PICKER_W - 22.0)
    }
}

fn refs_per_row(w: f32) -> usize {
    ((w + 8.0) / 34.0).floor().max(1.0) as usize
}

/// Height of the color editor in a page `w` wide.
fn editor_h(w: f32) -> f32 {
    let (_, dy, cw) = editor_fields(w);
    let rows = palette_keys().len().div_ceil(refs_per_row(cw)) as f32;
    // The field, a line for a wrong color, the heading, the swatches.
    let fields = dy + 34.0 + 34.0 + 10.0 + rows * 34.0;
    fields.max(ColorPicker::height(SQUARE_H)) + 24.0
}

/// The icon of a section: what its keys are about.
fn section_icon(id: &str) -> &'static str {
    match id {
        "themes" => "ui/image",
        "palette" => "ui/palette",
        "style" => "ui/brush",
        "control" => "ui/properties",
        "icons" => "ui/launcher",
        "bar" => "ui/window",
        "panel" => "ui/layers",
        "dock" => "ui/grid",
        "chat" => "ui/message-circle",
        "glass" => "ui/blur",
        "lock" => "ui/lock",
        "overview" => "ui/copy",
        "terminal" => "ui/window",
        "notes" => "ui/doc",
        "tasks" => "ui/check",
        "code" => "ui/type",
        "widget" => "ui/plugins",
        _ => "ui/swatches",
    }
}

/// The ground of the sections, with the round corners of the card at its left.
fn side_ground(cv: &mut Canvas, card: R, w: f32) {
    let t = theme::current();
    let c = t.color("palette.soft");
    clipped(cv, (card.0, card.1, w, card.3), |cv| fill_rrect(cv, card.0, card.1, card.2, card.3, t.num("style.radius").round(), c));
}

/// A tiny desktop drawn with theme `t`: background, bar, a panel and the dock.
fn mini(cv: &mut Canvas, r: R, t: &Theme) {
    let rad = 10.0;
    fill_rrect(cv, r.0, r.1, r.2, r.3, rad, t.color("palette.background"));
    fill_rrect(cv, r.0, r.1, r.2, 12.0, rad.min(6.0), t.color("bar.background"));
    fill_rect(cv, r.0, r.1 + 6.0, r.2, 6.0, t.color("bar.background"));
    let card = (r.0 + 14.0, r.1 + 20.0, r.2 - 62.0, r.3 - 46.0);
    fill_rrect(cv, card.0, card.1, card.2, card.3, (t.num("style.radius") * 0.4).round(), t.color("panel.card"));
    fill_rrect(cv, card.0 + 8.0, card.1 + 8.0, card.2 * 0.55, 4.0, 2.0, t.color("palette.text"));
    fill_rrect(cv, card.0 + 8.0, card.1 + 17.0, card.2 * 0.4, 4.0, 2.0, t.color("palette.muted"));
    fill_rrect(cv, card.0 + card.2 - 26.0, card.1 + card.3 - 13.0, 18.0, 7.0, 3.5, t.color("palette.accent"));
    let dock = (r.0 + r.2 / 2.0 - 30.0, r.1 + r.3 - 18.0, 60.0, 13.0);
    fill_rrect(cv, dock.0, dock.1, dock.2, dock.3, (t.num("dock.radius") * 0.35).round(), t.color("dock.background"));
    for k in 0..3 {
        let col = if k == 1 { t.color("palette.accent") } else { t.color("palette.muted") };
        fill_circle(cv, dock.0 + 15.0 + k as f32 * 15.0, dock.1 + 6.5, 3.5, col);
    }
}

impl View {
    fn page_entries(&self) -> Vec<&'static Entry> {
        if self.page == 0 {
            return Vec::new();
        }
        let s = self.sections[self.page - 1];
        theme::entries().into_iter().filter(|e| e.section() == s).collect()
    }

    /// What decides `key` now: the user's value, else the theme's.
    fn spec(&self, key: &str) -> Value {
        match self.values.get(key) {
            Some(v) => v.clone(),
            None => theme::current().base_spec(key),
        }
    }

    fn reload(&mut self) {
        let t = theme::current();
        self.base = t.base.clone();
        self.values = t.user_values().clone();
        self.themes = theme::list().into_iter().filter_map(|i| theme::preview(&i.id).map(|p| (i, p))).collect();
        self.sections = sections();
        self.page = self.page.min(self.sections.len());
    }

    /// The theme's name and how many keys are changed.
    fn summary(&self) -> String {
        let name = match self.themes.iter().find(|(i, _)| i.id == self.base) {
            Some((i, _)) => labels::theme_name(&i.id, &i.name),
            None => self.base.clone(),
        };
        match self.values.len() {
            0 => name,
            k => format!("{name} · {}", labels::changes(k)),
        }
    }

    fn paint(&mut self, cv: &mut Canvas) {
        self.hits.clear();
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        let pw = (w - 48.0).min(900.0);
        let ph = (h - 24.0).min(620.0);
        let r = (((w - pw) / 2.0).round(), 12.0, pw, ph);
        // On the soft shadow of a menu: it stands over the desktop as one.
        let radius = theme::current().num("style.radius").round();
        lite_ui::hudmenu::shadow(cv, r, radius);
        lite_ui::glass::fill(cv, lite_ui::glass::Kind::Panel, r, radius, theme::current().color("panel.card"));
        self.panel = Some(r);
        self.stack.resize(pw);
        let stacked = self.stack.is_stacked();

        // The sections beside their keys; one over the other in a narrow panel.
        let foot = r.1 + ph - theme::current().num("style.radius");
        let under = r.1 + top::H;
        let nav = if stacked { (r.0, under, pw, foot - under) } else { (r.0, r.1 + parts::SIDE_TOP, NAV_W, foot - r.1 - parts::SIDE_TOP) };
        let left = if stacked { 0.0 } else { NAV_W };
        self.content = (r.0 + left, under, pw - left, r.1 + ph - under);
        let pages: Vec<&'static str> = std::iter::once("themes").chain(self.sections.iter().copied()).collect();
        let step = parts::ROW_ONE;
        let at = self.page as f32 * step;
        self.side.place(nav, pages.len() as f32 * step, Some((at, at + step)));
        self.nav_hits.clear();
        self.nav_hits.extend((0..pages.len()).map(|i| (self.side.row(i as f32 * step, step, parts::SIDE_PAD), Hit::Nav(i))));
        if !stacked {
            side_ground(cv, r, NAV_W);
            self.paint_nav(cv, &pages);
            self.paint_content(cv);
        } else {
            let body = self.content;
            match self.stack.frame(body.2) {
                Frame::Still(p) => self.paint_pane(cv, p, &pages),
                Frame::Slide { under, over, dx } => {
                    // The card is glass: each pane shows only on its side of the edge.
                    clipped(cv, (body.0, body.1, dx, body.3), |cv| self.paint_pane(cv, under, &pages));
                    clipped(cv, (body.0 + dx, body.1, body.2 - dx, body.3), |cv| cv.shifted(dx, 0.0, |cv| self.paint_pane(cv, over, &pages)));
                }
            }
        }
        self.paint_top(cv, r, stacked, &pages);

        if let Some((msg, until)) = self.toast {
            if Instant::now() < until {
                let msg = labels::ui(msg);
                let tw = self.text.width(msg, 13.0, Weight::Medium);
                let tr = (r.0 + (pw - tw) / 2.0 - 14.0, r.1 + ph - 46.0, tw + 28.0, 30.0);
                fill_rrect(cv, tr.0, tr.1, tr.2, tr.3, 15.0, c("chat.toast"));
                self.text.draw(cv, msg, tr.0 + 14.0, tr.1 + 20.0, 13.0, Weight::Medium, c("chat.toast_text"));
            }
        }
    }

    /// Close where a window has it, Back in a narrow panel, the page's name once it is
    /// scrolled away and what undoes every change.
    fn paint_top(&mut self, cv: &mut Canvas, r: R, stacked: bool, pages: &[&'static str]) {
        let inner = stacked && self.stack.depth() > 0;
        let at = (r.0 + 14.0, r.1 + top::CY - 17.0, 34.0, 34.0);
        let fill = Fill {
            back: inner.then(|| (Hit::Back, i18n::t("common.back"))),
            actions: if self.values.is_empty() { Vec::new() } else { vec![Action::named(Hit::ResetAll, "ui/refresh", labels::ui("reset_all"))] },
            ..Fill::default()
        };
        self.top.layout(&self.text, r.2, &fill);
        let shown = !stacked || inner;
        let barred = shown && top::scrolled(self.scroll.offset());
        let title = if barred { labels::section(pages[self.page]) } else { String::new() };
        let fx = &self.fx;
        cv.shifted(r.0, r.1, |cv| self.top.paint(cv, &mut self.text, &fill, Some(Mini { picture: None, title: &title }), false, |h| fx.get(h), 0.0));
        self.hits.extend(self.top.hits().filter_map(|(h, k)| Some(((h.0 + r.0, h.1 + r.1, h.2, h.3), k?))));
        IconButton::new("ui/close").paint(cv, at, self.fx.get(Hit::Close));
        self.hits.push((at, Hit::Close));
    }

    fn paint_pane(&mut self, cv: &mut Canvas, p: Pane, pages: &[&'static str]) {
        match p {
            Pane::Sections => self.paint_nav(cv, pages),
            Pane::Keys => self.paint_content(cv),
        }
    }

    fn paint_nav(&mut self, cv: &mut Canvas, pages: &[&'static str]) {
        let mark = !self.stack.is_stacked();
        let (text, fx, page) = (&mut self.text, &self.fx, self.page);
        let rows = &self.nav_hits;
        self.side.paint(cv, |cv| {
            for (i, id) in pages.iter().enumerate() {
                let r = rows[i].0;
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let label = text.fit(&labels::section(id), data::NAV_TEXT, Weight::Medium, r.2 - data::NAV_LABEL_X - 8.0);
                let ink = data::nav_row(cv, text, r, &label, "", Tone::Neutral, mark && i == page, fx.get(Hit::Nav(i)));
                icon::draw(cv, section_icon(id), r.0 + data::NAV_ICON_X, r.1 + r.3 / 2.0, data::NAV_ICON, ink);
            }
        });
    }

    /// The page, scrolled under the top: its title, then its themes or keys.
    fn paint_content(&mut self, cv: &mut Canvas) {
        let content = self.content;
        // A repaint of another part (a hover in the navigation, say) does not reach
        // the content: its hits and height stay as last laid out.
        let (x, w) = self.column();
        let (title, aside) = match self.page {
            0 => (labels::ui("title").to_string(), self.summary()),
            i => (labels::section(self.sections[i - 1]), String::new()),
        };
        self.title.layout(&self.text, (x, TITLE_TOP, w), TITLE, &title, &aside, 0);
        let mut height = None;
        clipped(cv, content, |cv| {
            std::mem::swap(&mut self.content_hits, &mut self.prev_content_hits);
            self.content_hits.clear();
            self.tracks.clear();
            let start = content.1 - self.scroll.offset();
            self.title.paint(cv, &mut self.text, start);
            let first = start + self.first();
            height = Some(self.first() + if self.page == 0 { self.paint_themes(cv, first) } else { self.paint_keys(cv, first) });
        });
        if let Some(height) = height {
            self.scroll.layout(height, content.3);
        }
        self.scroll.paint_bar(cv, (content.0, content.1, content.2 - 4.0, content.3));
    }

    /// Where the rows of a page start and how wide they are.
    fn column(&self) -> (f32, f32) {
        let pad = parts::page_pad(self.panel.map_or(0.0, |p| p.2));
        (self.content.0 + pad, (self.content.2 - 2.0 * pad).clamp(120.0, COLUMN))
    }

    /// From the top of a page to what is under its title.
    fn first(&self) -> f32 {
        (TITLE_TOP + self.title.h + TITLE_GAP).round()
    }

    /// The theme list and the "save as" field. Returns the content height.
    fn paint_themes(&mut self, cv: &mut Canvas, y0: f32) -> f32 {
        let (x0, w) = self.column();
        let t = theme::current();
        let fg = t.color("palette.text");
        // Two in a row at least, narrower where they must be.
        let cols = (((w + 12.0) / (THEME_W + 12.0)).floor() as usize).max(2);
        let tw = ((w + 12.0) / cols as f32 - 12.0).floor();
        let mut bottom = y0;
        for i in 0..self.themes.len() {
            let (col, row) = (i % cols, i / cols);
            let (x, y) = (x0 + col as f32 * (tw + 12.0), y0 + row as f32 * (THEME_H + 12.0));
            let tile = (x, y, tw, THEME_H);
            bottom = y + THEME_H;
            if !cv.visible(tile.0 - 4.0, tile.1 - 4.0, tile.2 + 8.0, tile.3 + 8.0) {
                // Its delete button (shown on hover) stays where it was drawn.
                if let Some(d) = self.prev_content_hits.iter().find(|(_, h)| *h == Hit::Delete(i)).copied() {
                    self.content_hits.insert(0, d);
                }
                self.content_hits.push((tile, Hit::Theme(i)));
                continue;
            }
            let selected = self.themes[i].0.id == self.base;
            let hv = self.fx.get(Hit::Theme(i));
            let pr = (x + 3.0, y + 3.0, tw - 6.0, 82.0);
            if selected || hv > 0.004 {
                let ring = if selected { t.color("palette.accent") } else { lite_ui::color::fade(t.color("panel.ring_hover"), hv) };
                fill_rrect(cv, pr.0 - 3.0, pr.1 - 3.0, pr.2 + 6.0, pr.3 + 6.0, 13.0, ring);
                fill_rrect(cv, pr.0 - 1.0, pr.1 - 1.0, pr.2 + 2.0, pr.3 + 2.0, 11.0, t.color("palette.panel"));
            }
            mini(cv, pr, &self.themes[i].1);
            let name = labels::theme_name(&self.themes[i].0.id, &self.themes[i].0.name);
            let ink = if selected { t.accent_ink() } else { fg };
            self.text.draw_fit(cv, &name, x + 3.0, y + 106.0, 14.0, Weight::Medium, ink, tw - 6.0);
            self.content_hits.push((tile, Hit::Theme(i)));
            if self.themes[i].0.user && (hv > 0.01 || self.fx.get(Hit::Delete(i)) > 0.01) {
                let at = (x + tw - 28.0, y + 4.0, 24.0, 24.0);
                IconButton::new("ui/close").fill(t.color("panel.card")).size(14.0).paint(cv, at, self.fx.get(Hit::Delete(i)));
                // Before the tile, so it wins.
                self.content_hits.insert(0, (at, Hit::Delete(i)));
            }
        }
        // Save as a new theme.
        let mut y = bottom + 24.0;
        self.text.draw_fit(cv, labels::ui("new_name"), x0, y + 12.0, parts::SMALL, Weight::Regular, t.color("palette.muted"), w);
        y += 24.0;
        let fr = (x0, y, (w - 42.0).min(320.0), 36.0);
        self.name.paint(cv, &mut self.text, fr, 14.0, "");
        self.content_hits.push((fr, Hit::Name));
        let at = (fr.0 + fr.2 + 6.0, y, 36.0, 36.0);
        IconButton::new("ui/check").accent().size(20.0).disabled(self.name.is_empty()).paint(cv, at, self.fx.get(Hit::SaveAs));
        self.content_hits.push((at, Hit::SaveAs));
        y + 36.0 + 30.0 - y0
    }

    /// The rows of the page's keys. Returns the content height.
    fn paint_keys(&mut self, cv: &mut Canvas, card_y: f32) -> f32 {
        let entries = self.page_entries();
        // All in one card, as the settings are.
        let (cx, cw) = self.column();
        let (x0, w) = (cx + CARD, cw - 2.0 * CARD);
        let y0 = card_y + CARD;
        let end = entries.last().and_then(|e| self.row_span(e.key)).map_or(0.0, |s| s.1) - ROW_GAP;
        parts::tile(cv, (cx, card_y, cw, end + 2.0 * CARD));
        let t = theme::current();
        let (fg, dim) = (t.color("palette.text"), t.color("palette.muted"));
        let mut y = y0;
        // The slider and the room of its value.
        let (sl, vw) = ((w * 0.5 - 50.0).clamp(60.0, 160.0), theme::text_size(parts::SMALL) / parts::SMALL * 40.0);
        for (i, e) in entries.iter().enumerate() {
            let row = (x0, y, w, ROW_H);
            let user = self.values.contains_key(e.key);
            let open = self.open_key == Some(e.key);
            // A slider's track and area go in also when the row is not
            // repainted: a drag may start on any row.
            if let Kind::Number { .. } = e.kind {
                let right = x0 + w - 12.0;
                let (s0, s1) = (right - vw - sl, right - vw - 10.0);
                self.tracks.push((i, s0, s1));
                self.content_hits.push(((s0 - 10.0, y, s1 - s0 + 20.0, ROW_H), Hit::Slider(i)));
            }
            if cv.visible(row.0, row.1, row.2, row.3) {
                if open {
                    fill_rrect(cv, row.0, row.1, row.2, row.3, data::row_radius(), data::selected_fill());
                } else {
                    data::row_hover(cv, row, self.fx.get(Hit::Row(i)));
                }
                let right = x0 + w - 12.0;
                let spec = spec_text(&self.spec(e.key), e.kind);
                let value_col = if user { fg } else { dim };
                let left_end = match e.kind {
                    Kind::Color => {
                        widgets::swatch(cv, (right - 30.0, y + 10.0, 30.0, 24.0), 6.0, t.color(e.key));
                        let s = self.text.fit(&spec, parts::SMALL, Weight::Regular, (w * 0.3).min(130.0));
                        let sw = self.text.width(&s, parts::SMALL, Weight::Regular);
                        self.text.draw(cv, &s, right - 42.0 - sw, y + 27.0, parts::SMALL, Weight::Regular, value_col);
                        right - 42.0 - sw
                    }
                    Kind::Number { min, max, .. } => {
                        let sw = self.text.width(&spec, parts::SMALL, Weight::Regular);
                        self.text.draw(cv, &spec, right - sw, y + 27.0, parts::SMALL, Weight::Regular, value_col);
                        let (s0, s1) = (right - vw - sl, right - vw - 10.0);
                        let v = (t.num(e.key) - min) / (max - min).max(1e-6);
                        widgets::slider(cv, s0, s1, y + ROW_H / 2.0, v, true);
                        s0 - 10.0
                    }
                    Kind::Flag => {
                        let on = t.flag(e.key);
                        widgets::switch(cv, right - widgets::SWITCH_W, y + (ROW_H - widgets::SWITCH_H) / 2.0, if on { 1.0 } else { 0.0 });
                        right - widgets::SWITCH_W
                    }
                    Kind::Choice(_) => {
                        // The chosen word; a click on the row moves to the next one.
                        let s = labels::choice(e.key, t.choice(e.key));
                        let s = self.text.fit(&s, parts::SMALL, Weight::Regular, (w * 0.4).min(200.0));
                        let sw = self.text.width(&s, parts::SMALL, Weight::Regular);
                        icons::chevron_down(cv, right - 8.0, y + ROW_H / 2.0, 16.0, dim);
                        self.text.draw(cv, &s, right - 22.0 - sw, y + 27.0, parts::SMALL, Weight::Regular, value_col);
                        right - 22.0 - sw
                    }
                };
                let room = left_end - if user { 38.0 } else { 8.0 } - (x0 + 12.0);
                self.text.draw_fit(cv, &labels::key(e.key), x0 + 12.0, y + 27.0, 14.0, Weight::Regular, fg, room);
                if user {
                    let at = (left_end - 34.0, y + ROW_H / 2.0 - 14.0, 28.0, 28.0);
                    IconButton::new("ui/refresh").size(15.0).color(dim).paint(cv, at, self.fx.get(Hit::Reset(i)));
                    self.content_hits.push((at, Hit::Reset(i)));
                }
            } else if user {
                // Its reset button, placed by the texts drawn last time.
                let kept = self.prev_content_hits.iter().filter(|(r, h)| matches!(h, Hit::Reset(j) if *j == i) && r.1 >= row.1 - 1.0 && r.1 < row.1 + ROW_H);
                self.content_hits.extend(kept);
            }
            self.content_hits.push((row, Hit::Row(i)));
            y += ROW_H;
            if open {
                y = self.paint_editor(cv, e.key, y);
            }
            y += ROW_GAP;
        }
        end + 2.0 * CARD + 30.0
    }

    /// The color editor under row `key`, from `y`; returns where it ends.
    fn paint_editor(&mut self, cv: &mut Canvas, key: &'static str, y: f32) -> f32 {
        let (cx, cw) = self.column();
        let (x0, w) = (cx + CARD, cw - 2.0 * CARD);
        let eh = editor_h(w);
        let area = (x0, y + 2.0, w, eh);
        let t = theme::current();
        if !cv.visible(area.0, area.1, area.2, area.3) {
            self.content_hits.push(((x0 + 12.0, y + 14.0, PICKER_W, ColorPicker::height(SQUARE_H)), Hit::Picker));
            // The hex field and the swatches, where the last paint put them.
            let kept = self.prev_content_hits.iter().filter(|(_, h)| matches!(h, Hit::Hex | Hit::Ref(_)));
            self.content_hits.extend(kept);
            return y + 2.0 + eh;
        }
        let pr = (x0 + 12.0, y + 14.0, PICKER_W, ColorPicker::height(SQUARE_H));
        self.picker.paint(cv, pr);
        self.content_hits.push(((pr.0 - 8.0, pr.1 - 8.0, pr.2 + 16.0, pr.3 + 16.0), Hit::Picker));
        // Typed value, then the palette colors to refer to.
        let (dx, dy, cw) = editor_fields(w);
        let cx = pr.0 + dx;
        let hr = (cx, pr.1 + dy, cw.min(220.0), 34.0);
        self.hex.paint(cv, &mut self.text, hr, 14.0, "");
        self.content_hits.push((hr, Hit::Hex));
        let mut ly = hr.1 + hr.3 + 20.0;
        if self.hex_bad {
            self.text.draw_fit(cv, labels::ui("bad_color"), cx + 2.0, ly - 4.0, parts::SMALL, Weight::Regular, t.color("palette.danger"), cw);
            ly += 14.0;
        }
        self.text.draw_fit(cv, labels::ui("palette_refs"), cx + 2.0, ly, parts::SMALL, Weight::Regular, t.color("palette.muted"), cw);
        let spec = self.spec(key);
        let spec = spec.as_str().unwrap_or("");
        let per_row = refs_per_row(cw);
        for (j, pk) in palette_keys().into_iter().enumerate() {
            let (col, row) = (j % per_row, j / per_row);
            let (sx, sy) = (cx + col as f32 * 34.0, ly + 10.0 + row as f32 * 34.0);
            let short = pk.trim_start_matches("palette.");
            let refers = spec.split('/').next().is_some_and(|h| h == format!("@{short}") || h == format!("@{pk}"));
            if refers {
                fill_rrect(cv, sx - 3.0, sy - 3.0, 32.0, 32.0, 9.0, t.color("palette.accent"));
            } else {
                widgets::highlight(cv, (sx - 3.0, sy - 3.0, 32.0, 32.0), 9.0, 0.16, self.fx.get(Hit::Ref(j)));
            }
            widgets::swatch(cv, (sx, sy, 26.0, 26.0), 7.0, t.color(pk));
            if pk != key {
                self.content_hits.push(((sx - 3.0, sy - 3.0, 32.0, 32.0), Hit::Ref(j)));
            }
        }
        y + 2.0 + eh
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(h) = self.hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h) {
            return Some(h);
        }
        let nav = !self.stack.is_stacked() || self.stack.depth() == 0;
        if nav && self.side.contains(x, y) {
            return self.nav_hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h);
        }
        if (nav && self.stack.is_stacked()) || !inside(self.content, x, y) {
            return None;
        }
        self.content_hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    /// Where the rows of the current page start and end, in content coordinates.
    fn row_span(&self, key: &str) -> Option<(f32, f32)> {
        let mut y = 0.0;
        let w = self.column().1 - 2.0 * CARD;
        for e in self.page_entries() {
            let open = self.open_key == Some(e.key);
            let h = ROW_H + if open { editor_h(w) + 2.0 } else { 0.0 } + ROW_GAP;
            if e.key == key {
                return Some((y, y + h));
            }
            y += h;
        }
        None
    }
}

struct ThemePanel {
    ov: Overlay,
    v: View,
    fx_running: bool,
}

impl ThemePanel {
    fn mark(&self, cx: &mut Cx<Self>) {
        if let Some(id) = self.ov.id {
            cx.mark(id);
        }
    }

    fn open(&mut self, cx: &mut Cx<Self>) {
        if !self.ov.is_open() {
            self.v.reload();
            self.v.fx.reset();
            self.v.open_key = None;
            self.v.hex.focused = false;
            self.v.name.focused = false;
            self.v.stack.reset();
            self.ov.open(cx);
        }
    }

    fn write(&mut self) {
        if let Err(e) = theme::write_user(&self.v.base, &self.v.values) {
            eprintln!("lite-theme: cannot write the theme: {e}");
        }
        self.v.pending = false;
        self.v.last_write = Instant::now();
    }

    /// Writes now, or as soon as the last write is old enough.
    fn changed(&mut self, cx: &mut Cx<Self>) {
        self.v.pending = true;
        if self.v.last_write.elapsed() >= WRITE_EVERY {
            self.write();
        }
        self.mark(cx);
    }

    fn set(&mut self, cx: &mut Cx<Self>, key: &str, v: Value) {
        if self.v.values.get(key) != Some(&v) {
            self.v.values.insert(key.to_string(), v);
            self.changed(cx);
        }
    }

    fn unset(&mut self, cx: &mut Cx<Self>, key: &str) {
        if self.v.values.remove(key).is_some() {
            self.changed(cx);
        }
    }

    /// Opens the color editor of `key` (or closes it when open).
    fn toggle_editor(&mut self, key: &'static str) {
        if self.v.open_key == Some(key) {
            self.v.open_key = None;
            self.v.hex.focused = false;
            return;
        }
        self.v.open_key = Some(key);
        self.v.picker = ColorPicker::new(theme::current().color(key));
        let spec = self.v.spec(key);
        self.v.hex = TextField::new(spec.as_str().unwrap_or(""));
        self.v.hex.max_len = 32;
        self.v.hex.allow = Some(|c| c.is_ascii_alphanumeric() || "#@/%._".contains(c));
        self.v.hex_bad = false;
        if let Some((a, b)) = self.v.row_span(key) {
            let from = self.v.first() + CARD;
            self.v.scroll.reveal(from + a, from + b);
        }
    }

    fn slider_to(&mut self, cx: &mut Cx<Self>, i: usize, x: f32) {
        let Some(e) = self.v.page_entries().get(i).copied() else { return };
        let Kind::Number { min, max, step } = e.kind else { return };
        let Some(&(_, x0, x1)) = self.v.tracks.iter().find(|(r, ..)| *r == i) else { return };
        let k = ((x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
        let v = (min + k * (max - min)) / step;
        let v = (v.round() * step).clamp(min, max);
        self.set(cx, e.key, num_value(v));
    }

    fn hex_typed(&mut self, cx: &mut Cx<Self>) {
        let Some(key) = self.v.open_key else { return };
        let s = self.v.hex.text().trim().to_string();
        match theme::check_color(&s) {
            Ok(col) if !s.is_empty() && s.trim_start_matches('@').split('/').next() != Some(key.trim_start_matches("palette.")) => {
                self.v.hex_bad = false;
                if !self.v.picker.dragging() {
                    self.v.picker.set(col);
                }
                self.set(cx, key, Value::String(s));
            }
            _ => self.v.hex_bad = !s.is_empty(),
        }
        self.mark(cx);
    }

    fn save_as(&mut self, cx: &mut Cx<Self>) {
        let name = self.v.name.text().trim().to_string();
        if name.is_empty() {
            return;
        }
        match theme::save_as(&name) {
            Ok(id) => {
                self.v.base = id;
                self.v.values.clear();
                self.write();
                self.v.name.set("");
                self.v.name.focused = false;
                self.v.themes = theme::list().into_iter().filter_map(|i| theme::preview(&i.id).map(|p| (i, p))).collect();
                self.v.toast = Some(("saved", Instant::now() + Duration::from_secs(2)));
            }
            Err(e) => eprintln!("lite-theme: cannot save {name:?}: {e}"),
        }
        self.mark(cx);
    }

    fn press(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        self.v.stack.settle();
        let hit = self.v.hit_at(x, y);
        if !matches!(hit, Some(Hit::Hex)) {
            self.v.hex.focused = false;
        }
        if !matches!(hit, Some(Hit::Name)) {
            self.v.name.focused = false;
        }
        let entries = self.v.page_entries();
        match hit {
            Some(Hit::Close) => return self.ov.close(cx),
            Some(Hit::ResetAll) => {
                self.v.values.clear();
                self.write();
            }
            Some(Hit::Back) => {
                self.v.stack.back();
            }
            Some(Hit::Nav(i)) => {
                self.v.stack.show(Pane::Keys);
                self.v.page = i;
                self.v.open_key = None;
                self.v.scroll.reset();
            }
            Some(Hit::Theme(i)) => {
                // A chosen theme is applied as it is.
                self.v.base = self.v.themes[i].0.id.clone();
                self.v.values.clear();
                self.write();
            }
            Some(Hit::Delete(i)) => {
                let id = self.v.themes[i].0.id.clone();
                if theme::delete(&id).is_ok() && self.v.base == id {
                    self.v.base = self.v.themes.first().map(|t| t.0.id.clone()).unwrap_or_default();
                    self.write();
                }
                self.v.themes = theme::list().into_iter().filter_map(|i| theme::preview(&i.id).map(|p| (i, p))).collect();
            }
            Some(Hit::Name) => {
                self.v.name.focused = true;
                let fr = self.v.content_hits.iter().find(|(_, h)| *h == Hit::Name).map(|(r, _)| *r);
                if let Some(fr) = fr {
                    self.v.name.click(&self.v.text, fr, x, 14.0);
                }
            }
            Some(Hit::SaveAs) => self.save_as(cx),
            Some(Hit::Row(i)) => match entries.get(i) {
                Some(e) if e.kind == Kind::Color => self.toggle_editor(e.key),
                Some(e) if e.kind == Kind::Flag => {
                    let on = theme::current().flag(e.key);
                    self.set(cx, e.key, Value::Bool(!on));
                }
                Some(e) => {
                    if let Kind::Choice(options) = e.kind {
                        let now = theme::current().choice(e.key);
                        let i = options.iter().position(|o| *o == now).map_or(0, |i| (i + 1) % options.len());
                        self.set(cx, e.key, Value::String(options[i].to_string()));
                    }
                }
                _ => {}
            },
            Some(Hit::Slider(i)) => {
                self.v.drag = Some(Hit::Slider(i));
                self.slider_to(cx, i, x);
            }
            Some(Hit::Reset(i)) => {
                if let Some(e) = entries.get(i) {
                    self.unset(cx, e.key);
                    if self.v.open_key == Some(e.key) {
                        self.v.open_key = None;
                        self.toggle_editor(e.key);
                    }
                }
            }
            Some(Hit::Picker) => {
                if let Some(col) = self.v.picker.press(x, y) {
                    self.picked(cx, col);
                }
                if self.v.picker.dragging() {
                    self.v.drag = Some(Hit::Picker);
                }
            }
            Some(Hit::Hex) => {
                self.v.hex.focused = true;
                let hr = self.v.content_hits.iter().find(|(_, h)| *h == Hit::Hex).map(|(r, _)| *r);
                if let Some(hr) = hr {
                    self.v.hex.click(&self.v.text, hr, x, 14.0);
                }
            }
            Some(Hit::Ref(j)) => {
                if let (Some(key), Some(pk)) = (self.v.open_key, palette_keys().get(j).copied()) {
                    let spec = format!("@{}", pk.trim_start_matches("palette."));
                    self.v.hex.set(&spec);
                    self.v.hex_bad = false;
                    self.set(cx, key, Value::String(spec));
                    self.v.picker.set(theme::current().color(pk));
                }
            }
            None => {
                if !self.v.panel.is_some_and(|r| inside(r, x, y)) {
                    return self.ov.close(cx);
                }
            }
        }
        self.mark(cx);
    }

    fn picked(&mut self, cx: &mut Cx<Self>, col: Color) {
        let Some(key) = self.v.open_key else { return };
        let spec = theme::to_hex(col);
        self.v.hex.set(&spec);
        self.v.hex_bad = false;
        self.set(cx, key, Value::String(spec));
    }
}

impl App for ThemePanel {
    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.v.hits);
        let v = &self.v;
        if !v.stack.is_stacked() || v.stack.depth() == 0 {
            out.hits_in(v.side.area(), Role::Item, &v.nav_hits);
        }
        if !v.stack.is_stacked() || v.stack.depth() > 0 {
            out.hits_in(v.content, Role::Button, &v.content_hits);
        }
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let v = &mut self.v;
        self.ov.paint(cv, |cv| v.paint(cv));
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if !self.ov.is(id) || !self.ov.is_open() {
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.v.pointer = (x, y);
                match self.v.drag {
                    Some(Hit::Slider(i)) => self.slider_to(cx, i, x),
                    Some(Hit::Picker) => {
                        if let Some(col) = self.v.picker.drag(x, y) {
                            self.picked(cx, col);
                        }
                    }
                    _ => {
                        let h = self.v.hit_at(x, y);
                        self.v.fx.hover(h);
                    }
                }
            }
            Pointer::Leave => {
                self.v.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => self.press(cx, x, y),
            Pointer::Release { button: BTN_LEFT, .. } => {
                if self.v.drag.take().is_some() {
                    self.v.picker.release();
                    if self.v.pending {
                        self.write();
                    }
                }
            }
            Pointer::Scroll { dy } => {
                let (x, y) = self.v.pointer;
                let v = &mut self.v;
                let nav = !v.stack.is_stacked() || v.stack.depth() == 0;
                if nav && v.side.contains(x, y) {
                    if let Some(id) = self.ov.id.filter(|_| v.side.wheel(x, y, dy)) {
                        cx.mark_area(id, v.side.area());
                    }
                } else if inside(v.content, x, y) && v.scroll.by(dy) {
                    self.mark(cx);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if self.v.hex.focused {
            match self.v.hex.key(k) {
                FieldEvent::Changed => self.hex_typed(cx),
                FieldEvent::Submit => self.v.hex.focused = false,
                FieldEvent::Ignored if k.code == keys::code::ESC => self.v.hex.focused = false,
                _ => {}
            }
            return self.mark(cx);
        }
        if self.v.name.focused {
            match self.v.name.key(k) {
                FieldEvent::Submit => self.save_as(cx),
                FieldEvent::Ignored if k.code == keys::code::ESC => self.v.name.focused = false,
                _ => {}
            }
            return self.mark(cx);
        }
        if k.code == keys::code::ESC {
            // Back to the sections first, where they have their own page.
            if self.v.stack.is_stacked() && self.v.stack.back() {
                return self.mark(cx);
            }
            self.ov.close(cx);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "open" => self.open(cx),
            "close" => self.ov.close(cx),
            "toggle" if self.ov.is_open() => self.ov.close(cx),
            "toggle" => self.open(cx),
            _ => {}
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        if !self.ov.is_open() {
            return; // read when it opens
        }
        // Edited by hand, or our own write coming back: take what the file says,
        // unless a change of ours still waits to be written.
        if !self.v.pending {
            let t = theme::current();
            self.v.base = t.base.clone();
            self.v.values = t.user_values().clone();
        }
        if let Some(key) = self.v.open_key.filter(|_| !self.v.picker.dragging() && !self.v.hex.focused) {
            self.v.picker.set(theme::current().color(key));
        }
        self.mark(cx);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.ov.tick(cx);
        if self.v.pending && self.v.last_write.elapsed() >= WRITE_EVERY {
            self.write();
        }
        if self.v.toast.is_some_and(|(_, until)| Instant::now() >= until) {
            self.v.toast = None;
            self.mark(cx);
        }
        let running = self.v.fx.running();
        let scrolling = self.v.scroll.running();
        let sliding = self.v.stack.tick();
        let side = self.v.side.running();
        self.fx_running = !running.is_empty() || scrolling || sliding || side;
        let Some(id) = self.ov.id.filter(|_| self.ov.is_open() && !self.ov.cpu_fade()) else { return };
        if scrolling || sliding {
            cx.mark(id);
            return;
        }
        if side {
            cx.mark_area(id, self.v.side.area());
        }
        for h in running {
            if let Some(r) = self.v.nav_hits.iter().find(|(_, x)| *x == h).and_then(|(r, _)| self.v.side.seen(*r)) {
                cx.mark_area(id, r);
                continue;
            }
            let areas: Vec<R> = self.v.hits.iter().chain(self.v.content_hits.iter()).filter(|(_, x)| *x == h).map(|(r, _)| *r).collect();
            for r in areas {
                // Hover marks of the scrolled content stay inside it.
                let r = lite_ui::geom::inflate(r, 3.0);
                if self.v.hits.iter().any(|(_, x)| *x == h) || overlaps(r, self.v.content) {
                    cx.mark_area(id, r);
                }
            }
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.ov.is(id) && (self.ov.animating() || self.fx_running)
    }

    fn wake_in(&self) -> Option<Duration> {
        let mut at: Option<Duration> = None;
        if self.v.pending {
            at = Some(WRITE_EVERY.saturating_sub(self.v.last_write.elapsed()));
        }
        if let Some((_, until)) = self.v.toast {
            let d = until.saturating_duration_since(Instant::now());
            at = Some(at.map_or(d, |a| a.min(d)));
        }
        at
    }
}

fn main() {
    // The shell theme keys and built-in themes, before anything draws.
    lite_core::theme::init();
    lite_ui::i18n::load("lite-theme", include_str!("../i18n/en.json"));
    let start_open = bus::panel_command_line(bus::THEME);
    app::run(bus::THEME, |cx: &mut Cx<ThemePanel>| {
        let mut p = ThemePanel {
            ov: Overlay::new("lite-theme", "panel.settings_backdrop"),
            v: View {
                text: Text::new(),
                sections: sections(),
                page: 0,
                themes: Vec::new(),
                base: String::new(),
                values: FxMap::default(),
                open_key: None,
                picker: ColorPicker::new(Color::BLACK),
                hex: TextField::default(),
                hex_bad: false,
                name: {
                    let mut f = TextField::default();
                    f.max_len = 40;
                    f
                },
                top: Top::default(),
                title: PageTitle::default(),
                scroll: Scroll::default(),
                side: SideColumn::default(),
                stack: PaneStack::new(&[Pane::Sections, Pane::Keys]),
                fx: Fades::default(),
                hits: Vec::new(),
                nav_hits: Vec::new(),
                content_hits: Vec::new(),
                prev_content_hits: Vec::new(),
                tracks: Vec::new(),
                panel: None,
                content: (0.0, 0.0, 0.0, 0.0),
                drag: None,
                pointer: (0.0, 0.0),
                pending: false,
                last_write: Instant::now() - WRITE_EVERY,
                toast: None,
            },
            fx_running: false,
        };
        if start_open {
            p.open(cx);
        }
        p
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_color_editor_holds_its_palette_at_every_width() {
        lite_core::theme::init();
        let k = palette_keys().len();
        for w in [230.0, 288.0, 399.0, 400.0, 560.0] {
            let (dx, dy, cw) = editor_fields(w);
            assert!(dx + cw <= w - 24.0 + 0.1 && cw >= 100.0, "{w}: {cw}");
            let rows = k.div_ceil(refs_per_row(cw)) as f32;
            assert!(dy + 34.0 + 34.0 + 10.0 + rows * 34.0 <= editor_h(w) - 24.0, "{w}");
        }
    }
}
