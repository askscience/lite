//! A select control and its drop-down menu. LiteAura: `menu.js` (`menuSurface`,
//! `menuItem`) and `selectControl` of `field.js`; [`ContextMenu`] is the
//! right-click menu of `contextMenu.js` (headings, separators, checks,
//! disabled items, shortcuts, submenus), worked with the pointer or the keys.
//!
//! [`Select`] draws the closed control (the chosen value and its chevron);
//! [`Menu`] is the list that opens from it, placed below the control (above when
//! there is no room) and kept inside the window. The app owns the menu, hands it
//! pointer positions and paints it last, over everything.
//!
//! ```ignore
//! Select::new(&label).open(open).paint(cv, &mut text, r, hover);
//! // on click:
//! let m = Menu::open(&text, &names, Some(chosen), r, (win_w, win_h));
//! // over everything:
//! m.paint(cv, &mut text, |i| fx.get(i));
//! ```

use std::rc::Rc;

use resvg::tiny_skia::{Color, Pixmap, PixmapPaint};

use crate::access::{self, Info, Role};
use crate::canvas::Canvas;
use crate::color::fade;
use crate::geom::{inside, R};
use crate::icons::{self, IconFn};
use crate::overlay;
use crate::text::{baseline, cut_with, Metrics, Text, Weight};
use crate::theme;
use crate::widgets;

/// Height of a menu row.
pub const ROW_H: f32 = 36.0;
/// Room at the sides of a row, and the size of its label.
const ROW_PAD: f32 = 11.0;
const LABEL: f32 = 14.0;
const PAD: f32 = 6.0;
const MAX_ROWS: usize = 9;

/// The corners of a menu at the normal `style.radius`.
pub(crate) const MENU_R: f32 = 15.0;

/// The soft fill of the row under the pointer.
fn row_light(cv: &mut Canvas, r: R, t: f32) {
    access::add(cv, r, Info::default);
    if t > 0.004 {
        let th = theme::current();
        crate::canvas::fill_rrect(cv, r.0, r.1, r.2, r.3, th.num("style.control_radius"), fade(th.color("palette.soft2"), t.min(1.0)));
    }
}

/// The icon of every closed select, and of one that opens something else (a
/// calendar).
const CHEVRON: f32 = 16.0;
const SELECT_ICON: f32 = 15.0;
const SELECT_TEXT: f32 = 13.5;

/// A closed select (LiteAura `selectControl`): the field look with the chosen
/// value, cut before the chevron at its right. The list it opens is a [`Menu`].
///
/// ```ignore
/// Select::new(&label).open(menu_open).paint(cv, &mut text, r, hover);
/// Select::new(&date).icon(icons::calendar).paint(cv, &mut text, r, hover);
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Select<'a> {
    label: &'a str,
    icon: Option<IconFn>,
    open: bool,
    disabled: bool,
    small: bool,
    lead: f32,
}

impl<'a> Select<'a> {
    pub fn new(label: &'a str) -> Select<'a> {
        Select { label, icon: None, open: false, disabled: false, small: false, lead: 0.0 }
    }

    /// `icon` instead of the chevron: what opens is not a list.
    pub fn icon(self, icon: IconFn) -> Select<'a> {
        Select { icon: Some(icon), ..self }
    }

    /// Its list is open: the border of a focused field.
    pub fn open(self, open: bool) -> Select<'a> {
        Select { open, ..self }
    }

    /// Faint, with no hover.
    pub fn disabled(self, disabled: bool) -> Select<'a> {
        Select { disabled, ..self }
    }

    /// Room before the label ([`ICON_LEAD`]) for a picture the caller draws: an
    /// app's icon, centred 22 px from the left edge.
    pub fn lead(self, lead: f32) -> Select<'a> {
        Select { lead, ..self }
    }

    /// Tighter, for a row of small controls (Studio's).
    pub fn small(self) -> Select<'a> {
        Select { small: true, ..self }
    }

    /// Paints it filling `r`. `hover` goes from 0 to 1.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, r: R, hover: f32) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        access::add(cv, r, || Info::new(Role::Select, self.label).on(self.open).disabled(self.disabled));
        let th = theme::current();
        let radius = crate::field::radius(r.3);
        crate::field::frame(cv, r, radius, self.open);
        if !self.disabled {
            widgets::highlight(cv, r, radius, 0.05, hover);
        }
        let (size, pad, room, chevron) = if self.small { (12.0, 10.0, 32.0, 14.0) } else { (SELECT_TEXT, 14.0, 44.0, 18.0) };
        let (ink, dim) = if self.disabled { ("palette.faint", "palette.faint") } else { ("palette.text", "palette.muted") };
        let cy = r.1 + r.3 / 2.0;
        text.draw_fit(cv, self.label, r.0 + pad + self.lead, (cy + size * 0.36).round(), size, Weight::Regular, th.color(ink), (r.2 - room - self.lead).max(0.0));
        let px = match (self.small, self.icon) {
            (true, _) => 13.0,
            (_, Some(_)) => SELECT_ICON,
            _ => CHEVRON,
        };
        self.icon.unwrap_or(icons::chevron_down)(cv, r.0 + r.2 - chevron, cy, px, th.color(dim));
    }
}

/// A drop-down list of choices.
#[derive(Clone, Debug)]
pub struct Menu {
    /// The labels, fitted to the menu's width.
    pub items: Vec<String>,
    pub selected: Option<usize>,
    /// The card.
    pub rect: R,
    /// First row shown (a long menu scrolls by rows).
    pub first: usize,
    /// Room before the labels for a leading icon ([`Menu::open_with_icons`]).
    pub lead: f32,
}

/// Room a leading icon takes before a label.
pub const ICON_LEAD: f32 = 27.0;

impl Menu {
    /// A menu for `items` under (or over) `anchor`, inside a window of `bounds`
    /// (`text` measures the labels). A long menu shows nine rows, scrolled so the
    /// selected one shows.
    pub fn open(text: &impl Metrics, items: &[String], selected: Option<usize>, anchor: R, bounds: (f32, f32)) -> Menu {
        Menu::open_lead(text, items, selected, anchor, bounds, 0.0)
    }

    /// Like [`Menu::open`], with room for an icon before each label: an action
    /// menu (the "More" menu of a toolbar), painted with [`Menu::paint_actions`].
    pub fn open_with_icons(text: &impl Metrics, items: &[String], anchor: R, bounds: (f32, f32)) -> Menu {
        Menu::open_lead(text, items, None, anchor, bounds, ICON_LEAD)
    }

    /// Choices with a picture before each (apps and their icons), the chosen one
    /// checked: painted with [`Menu::paint_choices`].
    pub fn open_choices(text: &impl Metrics, items: &[String], selected: Option<usize>, anchor: R, bounds: (f32, f32)) -> Menu {
        Menu::open_lead(text, items, selected, anchor, bounds, ICON_LEAD)
    }

    fn open_lead(text: &impl Metrics, items: &[String], selected: Option<usize>, anchor: R, bounds: (f32, f32), lead: f32) -> Menu {
        let widest = items.iter().map(|s| text.width(s, LABEL, Weight::Regular)).fold(0.0, f32::max);
        let w = (widest + lead + 44.0).max(anchor.2).min(bounds.0 - 16.0);
        let rows = items.len().min(MAX_ROWS);
        let h = rows as f32 * ROW_H + 2.0 * PAD;
        let rect = overlay::popover(anchor, w, h, bounds);
        let fitted = items
            .iter()
            .map(|s| match cut_with(text, s, LABEL, Weight::Regular, w - lead - 44.0) {
                None => s.clone(),
                Some(i) => format!("{}…", &s[..i]),
            })
            .collect();
        let first = selected.map(|s| s.saturating_sub(MAX_ROWS - 1)).unwrap_or(0).min(items.len().saturating_sub(rows));
        Menu { items: fitted, selected, rect, first, lead }
    }

    fn rows(&self) -> usize {
        self.items.len().min(MAX_ROWS)
    }

    /// The rectangle of item `i`, when it shows.
    pub fn row_rect(&self, i: usize) -> Option<R> {
        if i < self.first || i >= self.first + self.rows() {
            return None;
        }
        let r = self.rect;
        Some((r.0 + PAD, r.1 + PAD + (i - self.first) as f32 * ROW_H, r.2 - 2.0 * PAD, ROW_H))
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        inside(self.rect, x, y)
    }

    /// The wheel (`dy` as [`crate::app::Pointer::Scroll`] gives it): scrolls a long menu by
    /// whole rows; true when it moved.
    pub fn scroll(&mut self, dy: f32) -> bool {
        let max = self.items.len().saturating_sub(self.rows());
        let to = (self.first as i64 + crate::wheel::steps(dy, ROW_H, 1) as i64).clamp(0, max as i64) as usize;
        let moved = to != self.first;
        self.first = to;
        moved
    }

    /// Paints the menu, the chosen item with a check at its end.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, hover: impl Fn(usize) -> f32) {
        let th = theme::current();
        let (fg, accent) = (th.color("palette.text"), th.color("palette.accent"));
        self.paint_rows(cv, text, hover, |_| fg, |cv, _, i, rr, _| {
            if self.selected == Some(i) {
                icons::check(cv, rr.0 + rr.2 - 16.0, rr.1 + rr.3 / 2.0, 16.0, accent);
            }
        });
    }

    /// Paints choices: `icon(cv, text, i, cx, cy)` draws row `i`'s picture in the
    /// lead, a check marks the chosen one.
    pub fn paint_choices(&self, cv: &mut Canvas, text: &mut Text, hover: impl Fn(usize) -> f32, mut icon: impl FnMut(&mut Canvas, &mut Text, usize, f32, f32)) {
        let th = theme::current();
        let (fg, accent) = (th.color("palette.text"), th.color("palette.accent"));
        self.paint_rows(cv, text, hover, |_| fg, |cv, text, i, rr, _| {
            icon(cv, text, i, rr.0 + ROW_PAD + 8.0, rr.1 + rr.3 / 2.0);
            if self.selected == Some(i) {
                icons::check(cv, rr.0 + rr.2 - 16.0, rr.1 + rr.3 / 2.0, 16.0, accent);
            }
        });
    }

    /// Paints an action menu: `color(i)` colors row `i` (text and icon: the
    /// danger color for Delete, faint for an action not available now) and
    /// `icon(cv, text, i, cx, cy, color)` draws its icon in the lead.
    pub fn paint_actions(&self, cv: &mut Canvas, text: &mut Text, hover: impl Fn(usize) -> f32, color: impl Fn(usize) -> Color, mut icon: impl FnMut(&mut Canvas, &mut Text, usize, f32, f32, Color)) {
        let lead = self.lead;
        self.paint_rows(cv, text, hover, &color, |cv, text, i, rr, fg| {
            if lead > 0.0 {
                icon(cv, text, i, rr.0 + ROW_PAD + 8.0, rr.1 + rr.3 / 2.0, fg);
            }
        });
    }

    fn paint_rows(&self, cv: &mut Canvas, text: &mut Text, hover: impl Fn(usize) -> f32, color: impl Fn(usize) -> Color, mut extra: impl FnMut(&mut Canvas, &mut Text, usize, R, Color)) {
        let th = theme::current();
        let r = self.rect;
        widgets::card(cv, r, th.round(MENU_R), th.color("control.menu"));
        access::menu(cv, r, self.first, self.items.len().saturating_sub(self.rows()));
        for i in self.first..self.first + self.rows() {
            let Some(rr) = self.row_rect(i) else { continue };
            row_light(cv, rr, hover(i));
            let base = (rr.1 + rr.3 / 2.0 + LABEL * 0.36).round();
            let fg = color(i);
            access::add(cv, rr, || Info::new(Role::MenuItem, &self.items[i]).on(self.selected == Some(i)).disabled(fg == th.color("palette.faint")));
            text.draw(cv, &self.items[i], rr.0 + ROW_PAD + self.lead, base, LABEL, Weight::Regular, fg);
            extra(cv, text, i, rr, fg);
        }
    }
}

// ---------- context menu ----------

/// One line of a [`ContextMenu`].
#[derive(Clone, Debug)]
pub enum Entry {
    /// A small capitalised title (the menu's subject).
    Heading(String),
    /// The menu's subject as a picture of it (a window), its name on it.
    Picture(Picture),
    Item(Item),
    Separator,
    /// A row that opens a menu beside it (on hover or click).
    Submenu(Item, Vec<Entry>),
}

/// The head of a menu about something that has a picture ([`Entry::Picture`]).
#[derive(Clone, Debug, Default)]
pub struct Picture {
    pub title: String,
    /// The picture, made at [`ContextMenu::picture_size`] in device pixels; a smaller
    /// one (an icon) stands in the middle.
    pub picture: Option<Rc<Pixmap>>,
    /// The button at its top right: only its `id` and `label` count.
    pub close: Option<Item>,
}

/// An action of a [`ContextMenu`]: `id` is what a click returns.
#[derive(Clone, Debug, Default)]
pub struct Item {
    pub id: u32,
    pub label: String,
    /// A catalog icon name (`ui/plus`).
    pub icon: Option<&'static str>,
    /// A check before the label, the label in the accent.
    pub checked: bool,
    /// Faded, takes no click.
    pub disabled: bool,
    /// In the danger color.
    pub danger: bool,
    /// The keys that do the same (`Ctrl+N`), shown at the right.
    pub keys: Option<String>,
}

impl Item {
    pub fn new(id: u32, label: impl Into<String>, icon: &'static str) -> Item {
        Item { id, label: label.into(), icon: Some(icon), ..Item::default() }
    }

    pub fn checked(mut self, on: bool) -> Item {
        self.checked = on;
        self
    }

    pub fn disabled(mut self, on: bool) -> Item {
        self.disabled = on;
        self
    }
}

/// What a key did to an open context menu ([`ContextMenu::key`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Nav {
    /// An item was chosen: close the menu and act.
    Item(u32),
    /// The menu changed: repaint it.
    Moved,
    /// Left or Right with nothing to open or leave here: a menu bar goes to the
    /// menu before or after.
    Before,
    After,
    /// Escape: close it.
    Close,
    /// Not a key of the menu.
    None,
}

/// What a click on an open context menu did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Click {
    /// An item was chosen: close the menu and act.
    Item(u32),
    /// On the menu but no action (a heading, a disabled item, a submenu row).
    Inside,
    /// Outside every open menu: close it.
    Outside,
}

const CTX_TEXT: f32 = LABEL;
const CTX_HEAD: f32 = 10.5;
const CTX_HEAD_H: f32 = 24.0;
const CTX_SEP_H: f32 = 9.0;
/// A picture's height, the space under it and its corners; the least width of a menu
/// with one.
const CTX_PIC_H: f32 = 118.0;
const CTX_PIC_GAP: f32 = 6.0;
const CTX_PIC_R: f32 = 12.0;
const CTX_PIC_W: f32 = 240.0;
const CTX_MIN_W: f32 = 200.0;
const CTX_MAX_W: f32 = 320.0;
/// Shortcuts: their size, and the space before them.
const CTX_KEYS: f32 = 12.0;
const CTX_KEYS_GAP: f32 = 22.0;
/// How much wider a menu with shortcuts may be.
const CTX_KEYS_MAX: f32 = 100.0;
/// Check, icon and chevron columns, and the room after them.
const CTX_MARK: f32 = 16.0;
const CTX_GAP: f32 = 11.0;

/// The measures of a [`ContextMenu`].
#[derive(Debug)]
struct Look {
    /// Around the rows; a row's height and what it keeps at its sides.
    pad: f32,
    row: f32,
    side: f32,
    label: Weight,
    /// The icons and the space after them.
    icon: f32,
    gap: f32,
    /// A separator: its height, and whether it has a line.
    sep: f32,
    line: bool,
    radius: f32,
    min: f32,
    max: f32,
    /// How far the shadow reaches.
    reach: f32,
}

static PLAIN: Look =
    Look { pad: PAD, row: ROW_H, side: ROW_PAD, label: Weight::Regular, icon: CTX_MARK, gap: CTX_GAP, sep: CTX_SEP_H, line: true, radius: MENU_R, min: CTX_MIN_W, max: CTX_MAX_W, reach: 12.0 };

/// Under the top bar ([`ContextMenu::bar`]).
static BAR: Look = Look { pad: 7.0, row: 36.3, side: 12.0, label: Weight::Medium, icon: 20.0, gap: 14.0, sep: 7.0, line: false, radius: 17.0, min: 248.0, max: 340.0, reach: 68.0 };

/// A right-click menu (LiteAura `contextMenu.js`): items with an icon, a check
/// and a disabled look, shortcuts, headings, separators, and submenus that open
/// beside their row. The app owns it, hands it pointer positions, wheel turns and
/// keys, and paints it last; it fits inside `bounds`, and one taller than the
/// room there is scrolls.
#[derive(Clone, Debug)]
pub struct ContextMenu {
    pub entries: Vec<Entry>,
    /// The card.
    pub rect: R,
    /// The rows as they lie with nothing scrolled ([`ContextMenu::row_rect`]).
    rows: Vec<R>,
    /// Whether any row is checked, and whether any has an icon: else there is no
    /// column for it.
    columns: (bool, bool),
    /// How far the rows are scrolled up, and how far they can be.
    off: f32,
    max: f32,
    pub hover: Option<usize>,
    /// The open submenu: the row it belongs to and its menu.
    pub sub: Option<(usize, Box<ContextMenu>)>,
    bounds: (f32, f32),
    look: &'static Look,
}

/// Whether any of `entries` is checked, and whether any has an icon.
fn columns(entries: &[Entry]) -> (bool, bool) {
    let any = |f: &dyn Fn(&Item) -> bool| entries.iter().any(|e| matches!(e, Entry::Item(it) | Entry::Submenu(it, _) if f(it)));
    (any(&|it| it.checked), any(&|it| it.icon.is_some()))
}

/// The room of those columns before the labels.
fn lead(look: &Look, (marks, icons): (bool, bool)) -> f32 {
    (marks as u8 + icons as u8) as f32 * (look.icon + look.gap)
}

impl ContextMenu {
    /// A menu for `entries` next to `anchor` (below it, or above when there is
    /// no room: over a dock at the bottom edge), inside `bounds`.
    pub fn open(text: &impl Metrics, entries: Vec<Entry>, anchor: R, bounds: (f32, f32)) -> ContextMenu {
        let (w, h) = ContextMenu::measure(text, &entries, &PLAIN);
        // Taller than the room on either side of the anchor: the larger one.
        let room = (bounds.1 - anchor.1 - anchor.3).max(anchor.1) - 12.0;
        let rect = overlay::popover(anchor, w, h.min(room.max(ROW_H + 2.0 * PAD)), bounds);
        ContextMenu::place(entries, rect, bounds, &PLAIN)
    }

    /// A menu of the top bar with its top left corner at (`x`, `y`), in the look of the
    /// bar's other menus ([`crate::hudmenu`]): in the page's tone, with roomier rows and
    /// groups set apart by a space.
    pub fn bar(text: &impl Metrics, entries: Vec<Entry>, x: f32, y: f32, bounds: (f32, f32)) -> ContextMenu {
        let (w, h) = ContextMenu::measure(text, &entries, &BAR);
        let edge = crate::hudmenu::EDGE;
        let h = h.min((bounds.1 - edge - y).max(BAR.row + 2.0 * BAR.pad));
        let x = x.min(bounds.0 - w - edge).max(edge).round();
        ContextMenu::place(entries, (x, y, w, h), bounds, &BAR)
    }

    /// A menu with its top left corner at (`x`, `y`) (a submenu beside its row),
    /// moved back inside `bounds`.
    pub fn at(text: &impl Metrics, entries: Vec<Entry>, x: f32, y: f32, bounds: (f32, f32)) -> ContextMenu {
        ContextMenu::beside(text, entries, x, y, bounds, &PLAIN)
    }

    fn beside(text: &impl Metrics, entries: Vec<Entry>, x: f32, y: f32, bounds: (f32, f32), look: &'static Look) -> ContextMenu {
        let (w, h) = ContextMenu::measure(text, &entries, look);
        let h = h.min((bounds.1 - 16.0).max(ROW_H + 2.0 * PAD));
        let x = x.min(bounds.0 - w - 8.0).max(8.0);
        let y = y.min(bounds.1 - h - 8.0).max(8.0);
        ContextMenu::place(entries, (x, y, w, h), bounds, look)
    }

    fn measure(text: &impl Metrics, entries: &[Entry], look: &Look) -> (f32, f32) {
        let mut widest: f32 = 0.0;
        let mut keys: f32 = 0.0;
        let mut h = 2.0 * look.pad;
        for e in entries {
            match e {
                Entry::Heading(s) => {
                    widest = widest.max(text.width(&s.to_uppercase(), CTX_HEAD, Weight::Medium) - lead(look, columns(entries)));
                    h += CTX_HEAD_H;
                }
                Entry::Item(it) => {
                    widest = widest.max(text.width(&it.label, CTX_TEXT, look.label));
                    if let Some(k) = &it.keys {
                        keys = keys.max(text.width(k, CTX_KEYS, Weight::Regular) + CTX_KEYS_GAP);
                    }
                    h += look.row;
                }
                Entry::Submenu(it, _) => {
                    widest = widest.max(text.width(&it.label, CTX_TEXT, look.label) + look.icon + look.gap);
                    h += look.row;
                }
                Entry::Separator => h += look.sep,
                Entry::Picture(_) => {
                    widest = widest.max(CTX_PIC_W - 2.0 * look.pad - 2.0 * look.side - lead(look, columns(entries)));
                    h += CTX_PIC_H + CTX_PIC_GAP;
                }
            }
        }
        // Padding, check, gap, icon, gap, label, padding.
        let w = (widest + 2.0 * look.pad + 2.0 * look.side + lead(look, columns(entries))).min(look.max) + keys.min(CTX_KEYS_MAX);
        (w.ceil().max(look.min), if look.line { h } else { h.ceil() })
    }

    fn place(mut entries: Vec<Entry>, rect: R, bounds: (f32, f32), look: &'static Look) -> ContextMenu {
        let mut rows = Vec::with_capacity(entries.len());
        let mut y = rect.1 + look.pad;
        for e in &mut entries {
            let h = match e {
                Entry::Heading(s) => {
                    *s = s.to_uppercase();
                    CTX_HEAD_H
                }
                Entry::Separator => look.sep,
                Entry::Picture(_) => CTX_PIC_H + CTX_PIC_GAP,
                _ => look.row,
            };
            rows.push((rect.0 + look.pad, y, rect.2 - 2.0 * look.pad, h));
            y += h;
        }
        let max = (y + look.pad - rect.1 - rect.3).max(0.0);
        let columns = columns(&entries);
        ContextMenu { entries, rect, rows, columns, off: 0.0, max, hover: None, sub: None, bounds, look }
    }

    /// The rectangle of entry `i` (outside the card while it is scrolled away).
    pub fn row_rect(&self, i: usize) -> Option<R> {
        self.rows.get(i).map(|r| (r.0, r.1 - self.off, r.2, r.3))
    }

    /// Where the picture of [`Entry::Picture`] is, if the menu has one.
    fn picture_rect(&self) -> Option<R> {
        let i = self.entries.iter().position(|e| matches!(e, Entry::Picture(_)))?;
        self.row_rect(i).map(|r| (r.0, r.1, r.2, CTX_PIC_H))
    }

    /// The size to make the picture at, logical pixels.
    pub fn picture_size(&self) -> Option<(f32, f32)> {
        self.picture_rect().map(|r| (r.2, r.3))
    }

    /// Gives the open menu its picture; returns the area to repaint.
    pub fn set_picture(&mut self, pm: Rc<Pixmap>) -> Option<R> {
        let r = self.picture_rect()?;
        for e in &mut self.entries {
            if let Entry::Picture(p) = e {
                p.picture = Some(pm.clone());
            }
        }
        Some(r)
    }

    /// The button on the picture `r`.
    fn close_rect(r: R) -> R {
        (r.0 + r.2 - 34.0, r.1 + 2.0, 32.0, 32.0)
    }

    /// The wheel over the menu, `dy` as [`crate::app::Pointer::Scroll`] gives it, at
    /// (`x`, `y`): scrolls a menu taller than its room. True when it moved.
    pub fn scroll(&mut self, x: f32, y: f32, dy: f32) -> bool {
        if let Some((_, m)) = self.sub.as_mut() {
            if m.contains(x, y) {
                return m.scroll(x, y, dy);
            }
        }
        inside(self.rect, x, y) && self.scroll_to(self.off + dy)
    }

    fn scroll_to(&mut self, off: f32) -> bool {
        let to = off.clamp(0.0, self.max).round();
        let moved = to != self.off;
        if moved {
            self.off = to;
            // The submenu stands beside a row that moved.
            self.sub = None;
        }
        moved
    }

    /// Whether (`x`, `y`) is on this menu or its submenu.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        inside(self.rect, x, y) || self.sub.as_ref().is_some_and(|(_, m)| m.contains(x, y))
    }

    /// Everything the menu covers (with its submenu and their shadows), to repaint.
    pub fn area(&self) -> R {
        let r = crate::geom::inflate(self.rect, self.look.reach);
        match &self.sub {
            Some((_, m)) => crate::geom::union(r, m.area()),
            None => r,
        }
    }

    /// Whether it has more rows than room.
    pub fn scrolls(&self) -> bool {
        self.max > 0.0
    }

    /// The row under the pointer or the keys, all there is to paint again when only that
    /// changed ([`ContextMenu::area`] is the same).
    pub fn lit(&self) -> Option<R> {
        match (&self.sub, self.hover) {
            (Some((_, m)), None) => m.lit(),
            (_, at) => at.and_then(|i| self.row_rect(i)).map(|r| crate::geom::inflate(r, 1.0)),
        }
    }

    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        if !inside(self.rect, x, y) {
            return None;
        }
        self.rows.iter().position(|r| inside(*r, x, y + self.off))
    }

    fn actionable(&self, i: usize) -> bool {
        match &self.entries[i] {
            Entry::Item(it) | Entry::Submenu(it, _) => !it.disabled,
            _ => false,
        }
    }

    fn open_sub(&mut self, text: &impl Metrics, i: usize) {
        if self.sub.as_ref().is_some_and(|(k, _)| *k == i) {
            return;
        }
        let Entry::Submenu(_, items) = &self.entries[i] else { return };
        let Some(row) = self.row_rect(i) else { return };
        let (w, _) = ContextMenu::measure(text, items, self.look);
        let mut x = row.0 + row.2 + self.look.pad + 4.0;
        if x + w > self.bounds.0 - 8.0 {
            x = self.rect.0 - w - 4.0;
        }
        let sub = ContextMenu::beside(text, items.clone(), x, row.1 - self.look.pad, self.bounds, self.look);
        self.sub = Some((i, Box::new(sub)));
    }

    /// The pointer moved to (`x`, `y`): hover, and open a submenu over its row
    /// (another row of this menu closes it). True when something changed.
    pub fn pointer(&mut self, text: &impl Metrics, x: f32, y: f32) -> bool {
        if let Some((_, m)) = self.sub.as_mut() {
            if m.contains(x, y) {
                let changed = m.pointer(text, x, y) || self.hover.is_some();
                self.hover = None;
                return changed;
            }
        }
        let at = self.row_at(x, y).filter(|&i| self.actionable(i));
        let mut changed = at != self.hover;
        self.hover = at;
        if let Some(i) = at {
            if matches!(self.entries[i], Entry::Submenu(..)) {
                let before = self.sub.as_ref().map(|(k, _)| *k);
                self.open_sub(text, i);
                changed |= before != Some(i);
            } else if self.sub.take().is_some() {
                changed = true;
            }
        } else if let Some((_, m)) = self.sub.as_mut() {
            changed |= m.hover.take().is_some();
        }
        changed
    }

    /// The next row a key can stop on after `from` (`None`: from the edge), going
    /// down or up, around the ends.
    fn step(&self, from: Option<usize>, down: bool) -> Option<usize> {
        let n = self.entries.len();
        let start = from.unwrap_or(if down { n.wrapping_sub(1) } else { 0 });
        (1..=n).map(|k| if down { start.wrapping_add(k) % n } else { (start + n - k) % n }).find(|&i| self.actionable(i))
    }

    fn hover_row(&mut self, i: Option<usize>) {
        self.hover = i;
        let Some(r) = i.and_then(|i| self.rows.get(i)).copied() else { return };
        // Into view.
        let (top, bottom) = (self.rect.1 + self.look.pad, self.rect.1 + self.rect.3 - self.look.pad);
        if r.1 - self.off < top {
            self.scroll_to(r.1 - top);
        } else if r.1 + r.3 - self.off > bottom {
            self.scroll_to(r.1 + r.3 - bottom);
        }
    }

    /// Puts the keyboard on the first row (a menu opened with the keys).
    pub fn first(&mut self) {
        self.hover_row(self.step(None, true));
    }

    /// Works the menu with the keys: Up and Down (Home, End) move, Enter chooses,
    /// Right opens a submenu and Left leaves it, Escape closes.
    pub fn key(&mut self, text: &impl Metrics, key: &crate::Key) -> Nav {
        use crate::keys::code;
        // The submenu has the keys while one of its rows is marked.
        if let Some((i, m)) = self.sub.as_mut() {
            if m.hover.is_some() {
                let i = *i;
                return match m.key(text, key) {
                    Nav::Before => {
                        self.sub = None;
                        self.hover = Some(i);
                        Nav::Moved
                    }
                    n => n,
                };
            }
        }
        let at = self.hover.or(self.sub.as_ref().map(|(i, _)| *i));
        let to = match key.code {
            code::ESC => return Nav::Close,
            code::DOWN => self.step(at, true),
            code::UP => self.step(at, false),
            code::HOME => self.step(None, true),
            code::END => self.step(None, false),
            code::LEFT => return Nav::Before,
            code::RIGHT | code::ENTER => {
                let Some(i) = at else { return if key.code == code::RIGHT { Nav::After } else { Nav::None } };
                return match &self.entries[i] {
                    Entry::Submenu(..) => {
                        self.open_sub(text, i);
                        self.hover = None;
                        if let Some((_, m)) = self.sub.as_mut() {
                            m.first();
                        }
                        Nav::Moved
                    }
                    Entry::Item(it) if key.code == code::ENTER => Nav::Item(it.id),
                    _ => Nav::After,
                };
            }
            _ => return Nav::None,
        };
        self.sub = None;
        self.hover_row(to);
        Nav::Moved
    }

    /// A click at (`x`, `y`).
    pub fn click(&mut self, text: &impl Metrics, x: f32, y: f32) -> Click {
        if let Some((_, m)) = self.sub.as_mut() {
            if m.contains(x, y) {
                return m.click(text, x, y);
            }
        }
        let Some(i) = self.row_at(x, y) else {
            return if inside(self.rect, x, y) { Click::Inside } else { Click::Outside };
        };
        match &self.entries[i] {
            Entry::Item(it) if !it.disabled => Click::Item(it.id),
            Entry::Picture(p) => match (&p.close, self.picture_rect()) {
                (Some(it), Some(r)) if inside(ContextMenu::close_rect(r), x, y) => Click::Item(it.id),
                _ => Click::Inside,
            },
            Entry::Submenu(it, _) if !it.disabled => {
                self.open_sub(text, i);
                Click::Inside
            }
            _ => Click::Inside,
        }
    }

    /// Paints the menu and its open submenu.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text) {
        let th = theme::current();
        let r = self.rect;
        let radius = th.round(self.look.radius);
        if std::ptr::eq(self.look, &BAR) {
            crate::motion::layer(cv, r, radius);
            let tone = th.color("palette.tone");
            crate::hudmenu::ground(cv, r, radius, tone, tone);
        } else {
            crate::glass::card(cv, crate::glass::Kind::Menu, r, radius, th.color("control.menu"));
        }
        // Its arrows are its own ([`ContextMenu::key`]): the runtime does not take them.
        access::add(cv, r, || Info::new(Role::Menu, ""));
        if self.max > 0.0 {
            let view = (r.0, r.1 + self.look.pad, r.2, r.3 - 2.0 * self.look.pad);
            crate::canvas::clipped(cv, view, |cv| self.paint_rows(cv, text));
            // An arrow in the edge that hides rows.
            let (x, ink) = (r.0 + r.2 / 2.0, th.color("palette.muted"));
            if self.off > 0.0 {
                crate::icon::draw(cv, "ui/chevron-up", x, r.1 + self.look.pad / 2.0 + 1.0, 10.0, ink);
            }
            if self.off < self.max {
                crate::icon::draw(cv, "ui/chevron-down", x, r.1 + r.3 - self.look.pad / 2.0 - 1.0, 10.0, ink);
            }
        } else {
            self.paint_rows(cv, text);
        }
        if let Some((_, m)) = &self.sub {
            m.paint(cv, text);
        }
    }

    fn paint_rows(&self, cv: &mut Canvas, text: &mut Text) {
        let th = theme::current();
        let look = self.look;
        let (fg, muted, accent, danger) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"), th.color("palette.danger"));
        for (i, e) in self.entries.iter().enumerate() {
            let Some(rr) = self.row_rect(i) else { continue };
            if !cv.visible(rr.0, rr.1, rr.2, rr.3) {
                continue;
            }
            let mid = rr.1 + rr.3 / 2.0;
            match e {
                Entry::Separator if !look.line => {}
                Entry::Separator => {
                    crate::canvas::fill_rect(cv, rr.0 + look.side, (mid - 0.5).round(), rr.2 - 2.0 * look.side, 1.0, th.color("control.separator"));
                }
                Entry::Picture(p) => paint_picture(cv, text, p, (rr.0, rr.1, rr.2, CTX_PIC_H)),
                Entry::Heading(s) => {
                    text.draw_fit(cv, s, rr.0 + look.side, (rr.1 + 6.0 + CTX_HEAD).round(), CTX_HEAD, Weight::Medium, muted, rr.2 - 20.0);
                }
                Entry::Item(it) | Entry::Submenu(it, _) => {
                    let open = self.sub.as_ref().is_some_and(|(k, _)| *k == i);
                    access::add(cv, rr, || Info::new(Role::MenuItem, &it.label).on(it.checked).disabled(it.disabled));
                    if self.hover == Some(i) || open {
                        row_light(cv, rr, 1.0);
                    }
                    let k = if it.disabled { 0.4 } else { 1.0 };
                    let label = fade(if it.danger { danger } else if it.checked { th.accent_ink() } else { fg }, k);
                    let icon_c = fade(if it.danger { danger } else { fg }, k);
                    let mut x = rr.0 + look.side;
                    if it.checked {
                        crate::icon::draw(cv, "ui/check", x + look.icon / 2.0, mid, CTX_MARK, fade(accent, k));
                    }
                    if self.columns.0 {
                        x += look.icon + look.gap;
                    }
                    if let Some(name) = it.icon {
                        crate::icon::draw(cv, name, x + look.icon / 2.0, mid, look.icon, icon_c);
                    }
                    if self.columns.1 {
                        x += look.icon + look.gap;
                    }
                    let chevron = matches!(e, Entry::Submenu(..));
                    let mut max = rr.0 + rr.2 - look.side - x - if chevron { look.icon + look.gap } else { 0.0 };
                    if let Some(keys) = &it.keys {
                        let kw = text.width(keys, CTX_KEYS, Weight::Regular);
                        text.draw_right(cv, keys, rr.0 + rr.2 - look.side, if look.line { (mid + CTX_KEYS * 0.36).round() } else { baseline(rr.1, rr.3, CTX_KEYS) }, CTX_KEYS, Weight::Regular, fade(muted, k));
                        max -= kw + 10.0;
                    }
                    text.draw_fit(cv, &it.label, x, if look.line { (mid + CTX_TEXT * 0.36).round() } else { baseline(rr.1, rr.3, CTX_TEXT) }, CTX_TEXT, look.label, label, max);
                    if chevron {
                        crate::icon::draw(cv, "ui/chevron-right", rr.0 + rr.2 - look.side - CTX_MARK / 2.0, mid, CTX_MARK, icon_c);
                    }
                }
            }
        }
    }
}

fn paint_picture(cv: &mut Canvas, text: &mut Text, p: &Picture, r: R) {
    let th = theme::current();
    let s = cv.scale();
    let mut on_picture = false;
    match &p.picture {
        Some(pm) if pm.width() as f32 >= r.2 * s - 1.5 => {
            cv.draw_device_pixmap(r.0, r.1, (**pm).as_ref(), &PixmapPaint::default());
            // Dark enough under the name, whatever the picture shows.
            crate::canvas::shade_down(cv, r, th.round(CTX_PIC_R), 0.45, Color::BLACK, 0.6, 1.0);
            on_picture = true;
        }
        other => {
            crate::canvas::fill_rrect(cv, r.0, r.1, r.2, r.3, th.round(CTX_PIC_R), th.color("palette.soft"));
            if let Some(pm) = other {
                let (w, h) = (pm.width() as f32 / s, pm.height() as f32 / s);
                cv.draw_device_pixmap(r.0 + (r.2 - w) / 2.0, r.1 + (r.3 - h) / 2.0, (**pm).as_ref(), &PixmapPaint::default());
            }
        }
    }
    let ink = if on_picture { Color::WHITE } else { th.color("palette.text") };
    text.draw_fit(cv, &p.title, r.0 + 12.0, r.1 + r.3 - 13.0, LABEL, Weight::Bold, ink, r.2 - 24.0);
    if let Some(it) = &p.close {
        let c = ContextMenu::close_rect(r);
        access::add(cv, c, || Info::new(Role::Button, &it.label));
        let (x, y) = (c.0 + c.2 / 2.0, c.1 + c.3 / 2.0);
        if on_picture {
            crate::canvas::fill_circle(cv, x, y, 12.0, crate::color::rgba(0, 0, 0, 0.32));
        }
        crate::icon::draw(cv, "ui/close", x, y, 16.0, ink);
    }
}

impl ContextMenu {
    /// The radius to cut the corners of a picture with before it is given.
    pub fn picture_radius() -> f32 {
        theme::current().round(CTX_PIC_R)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_heads_a_menu() {
        let close = Item { id: 9, label: "Close".into(), ..Item::default() };
        let head = Entry::Picture(Picture { title: "Notes".into(), picture: None, close: Some(close) });
        let mut m = ContextMenu::at(&Fixed, vec![head, Entry::Item(Item::new(1, "New", "ui/plus"))], 100.0, 100.0, (800.0, 600.0));
        assert_eq!(m.rect.2, CTX_PIC_W);
        assert_eq!(m.picture_size(), Some((CTX_PIC_W - 2.0 * PAD, CTX_PIC_H)));
        let r = m.picture_rect().unwrap();
        assert_eq!(m.click(&Fixed, r.0 + r.2 - 18.0, r.1 + 18.0), Click::Item(9));
        assert_eq!(m.click(&Fixed, r.0 + 20.0, r.1 + 60.0), Click::Inside);
        assert_eq!(m.click(&Fixed, r.0 + 20.0, r.1 + CTX_PIC_H + CTX_PIC_GAP + 10.0), Click::Item(1));
        // The keys pass it by; its picture comes later.
        m.first();
        assert_eq!(m.hover, Some(1));
        assert_eq!(m.set_picture(Rc::new(Pixmap::new(4, 4).unwrap())), Some(r));
        assert!(matches!(&m.entries[0], Entry::Picture(p) if p.picture.is_some()));
    }

    /// Every character is 10 px wide.
    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _: char, _: f32, _: Weight) -> f32 {
            10.0
        }
    }

    fn items(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("item {i}")).collect()
    }

    #[test]
    fn opens_below_or_above_inside_the_window() {
        let anchor = (100.0, 50.0, 120.0, 30.0);
        let m = Menu::open(&Fixed, &items(3), None, anchor, (800.0, 600.0));
        // Below the anchor, as wide as the anchor at least.
        assert_eq!(m.rect, (100.0, 84.0, 120.0, 3.0 * ROW_H + 2.0 * PAD));
        // No room below: above it.
        let low = (100.0, 500.0, 120.0, 30.0);
        let m = Menu::open(&Fixed, &items(3), None, low, (800.0, 600.0));
        assert_eq!(m.rect.1, 500.0 - m.rect.3 - 4.0);
        // Near the right edge: pulled back inside.
        let right = (760.0, 50.0, 120.0, 30.0);
        let m = Menu::open(&Fixed, &items(3), None, right, (800.0, 600.0));
        assert_eq!(m.rect.0, 800.0 - m.rect.2 - 8.0);
    }

    #[test]
    fn long_menus_scroll_by_rows() {
        let mut m = Menu::open(&Fixed, &items(20), Some(15), (0.0, 0.0, 100.0, 30.0), (800.0, 600.0));
        // The selected row shows: the last of the nine.
        assert_eq!(m.first, 7);
        assert!(m.row_rect(15).is_some());
        assert!(m.row_rect(6).is_none());
        assert!(m.scroll(15.0));
        assert_eq!(m.first, 8);
        for _ in 0..20 {
            m.scroll(15.0);
        }
        assert_eq!(m.first, 11);
        assert!(!m.scroll(15.0));
        assert!(m.scroll(-15.0));
        assert_eq!(m.first, 10);
    }

    #[test]
    fn labels_are_fitted() {
        let long = vec!["a".repeat(100)];
        let m = Menu::open(&Fixed, &long, None, (0.0, 0.0, 100.0, 30.0), (300.0, 600.0));
        // 284 px wide, 240 for the label: 23 characters and the ellipsis.
        assert_eq!(m.rect.2, 284.0);
        assert_eq!(m.items[0].chars().count(), 24);
        assert!(m.items[0].ends_with('…'));
    }

    fn voice_menu() -> Vec<Entry> {
        vec![
            Entry::Heading("Lite".into()),
            Entry::Item(Item::new(1, "New chat", "ui/plus")),
            Entry::Item(Item::new(2, "Close chat", "ui/close").disabled(true)),
            Entry::Separator,
            Entry::Submenu(
                Item::new(3, "Voice", "ui/mic"),
                vec![Entry::Item(Item::new(4, "Listen now", "ui/mic")), Entry::Separator, Entry::Item(Item::new(5, "Wake word", "ui/mic").checked(true))],
            ),
        ]
    }

    #[test]
    fn a_disabled_select_shows_no_hover() {
        let mut text = Text::new();
        let mut shot = |s: Select, hover: f32| {
            let mut pm = resvg::tiny_skia::Pixmap::new(120, 36).unwrap();
            s.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 120, 36), &mut text, (0.0, 0.0, 120.0, 36.0), hover);
            pm.take()
        };
        assert_ne!(shot(Select::new(""), 0.0), shot(Select::new(""), 1.0));
        assert_eq!(shot(Select::new("").disabled(true), 0.0), shot(Select::new("").disabled(true), 1.0));
        assert_ne!(shot(Select::new(""), 0.0), shot(Select::new("").open(true), 0.0));
    }

    #[test]
    fn context_menu_rows_clicks_and_submenus() {
        // Over a dock at the bottom edge: the menu opens above its anchor.
        let anchor = (20.0, 560.0, 36.0, 36.0);
        let mut m = ContextMenu::open(&Fixed, voice_menu(), anchor, (1024.0, 600.0));
        assert!(m.rect.1 + m.rect.3 <= anchor.1);
        assert_eq!(m.rect.3, 2.0 * PAD + CTX_HEAD_H + 3.0 * ROW_H + CTX_SEP_H);
        assert!(m.rect.2 >= CTX_MIN_W && m.rect.2 <= CTX_MAX_W);
        // The heading is capitalised.
        assert!(matches!(&m.entries[0], Entry::Heading(s) if s == "LITE"));
        let mid = |r: R| (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
        let (x, y) = mid(m.row_rect(1).unwrap());
        assert_eq!(m.click(&Fixed, x, y), Click::Item(1));
        // A disabled item and a heading take no action.
        let (x, y) = mid(m.row_rect(2).unwrap());
        assert_eq!(m.click(&Fixed, x, y), Click::Inside);
        assert!(!m.pointer(&Fixed, x, y) || m.hover.is_none());
        let (x, y) = mid(m.row_rect(0).unwrap());
        assert_eq!(m.click(&Fixed, x, y), Click::Inside);
        assert_eq!(m.click(&Fixed, 900.0, 10.0), Click::Outside);
        // Hovering the submenu row opens it beside the menu.
        let (x, y) = mid(m.row_rect(4).unwrap());
        assert!(m.pointer(&Fixed, x, y));
        let sub = m.sub.as_ref().map(|(_, s)| s.rect).unwrap();
        assert!(sub.0 >= m.rect.0 + m.rect.2);
        assert!(sub.1 + sub.3 <= 600.0 - 8.0);
        let (_, s) = m.sub.as_ref().unwrap();
        let (sx, sy) = mid(s.row_rect(2).unwrap());
        assert!(m.contains(sx, sy));
        assert_eq!(m.click(&Fixed, sx, sy), Click::Item(5));
        // Another row of the menu closes the submenu.
        let (x, y) = mid(m.row_rect(1).unwrap());
        assert!(m.pointer(&Fixed, x, y));
        assert!(m.sub.is_none());
        // Near the right edge the submenu goes to the left.
        let mut m = ContextMenu::open(&Fixed, voice_menu(), (950.0, 560.0, 36.0, 36.0), (1024.0, 600.0));
        let (x, y) = mid(m.row_rect(4).unwrap());
        m.pointer(&Fixed, x, y);
        let sub = m.sub.as_ref().map(|(_, s)| s.rect).unwrap();
        assert!(sub.0 + sub.2 <= m.rect.0);
    }

    fn press(code: u32) -> crate::Key {
        crate::Key { code, ch: None, letter: None, ctrl: false, shift: false, alt: false }
    }

    #[test]
    fn the_keys_work_a_context_menu() {
        use crate::keys::code;
        let mut m = ContextMenu::open(&Fixed, voice_menu(), (20.0, 10.0, 36.0, 20.0), (1024.0, 600.0));
        assert_eq!(m.key(&Fixed, &press(code::DOWN)), Nav::Moved);
        // The heading takes no key; Up from the first row goes round to the last.
        assert_eq!(m.hover, Some(1));
        assert_eq!(m.key(&Fixed, &press(code::ENTER)), Nav::Item(1));
        assert_eq!(m.key(&Fixed, &press(code::LEFT)), Nav::Before);
        assert_eq!(m.key(&Fixed, &press(code::RIGHT)), Nav::After);
        // The disabled row and the separator are passed over.
        m.key(&Fixed, &press(code::DOWN));
        assert_eq!(m.hover, Some(4));
        m.key(&Fixed, &press(code::RIGHT));
        assert_eq!(m.sub.as_ref().and_then(|(_, s)| s.hover), Some(0));
        m.key(&Fixed, &press(code::UP));
        assert_eq!(m.key(&Fixed, &press(code::ENTER)), Nav::Item(5));
        // Left leaves the submenu, not the menu.
        assert_eq!(m.key(&Fixed, &press(code::LEFT)), Nav::Moved);
        assert!(m.sub.is_none());
        assert_eq!(m.hover, Some(4));
        assert_eq!(m.key(&Fixed, &press(code::ESC)), Nav::Close);
    }

    #[test]
    fn a_menu_taller_than_its_room_scrolls() {
        use crate::keys::code;
        let rows: Vec<Entry> = (0..40).map(|i| Entry::Item(Item::new(i, format!("row {i}"), "ui/plus"))).collect();
        let mut m = ContextMenu::open(&Fixed, rows, (20.0, 4.0, 36.0, 26.0), (1024.0, 600.0));
        assert!(m.rect.1 >= 30.0 && m.rect.1 + m.rect.3 <= 600.0);
        let at = (m.rect.0 + 30.0, m.rect.1 + PAD + 5.0);
        assert_eq!(m.click(&Fixed, at.0, at.1), Click::Item(0));
        assert!(m.scroll(at.0, at.1, 2.0 * ROW_H));
        assert_eq!(m.click(&Fixed, at.0, at.1), Click::Item(2));
        // The last row comes into view with the keys.
        m.key(&Fixed, &press(code::END));
        let r = m.row_rect(39).unwrap();
        assert!(r.1 + r.3 <= m.rect.1 + m.rect.3);
        assert!(!m.scroll(at.0, at.1, 100.0));
    }

    #[test]
    fn a_menu_of_the_bar_has_its_own_measures() {
        let row = |i| Entry::Item(Item::new(i, "New", "ui/plus"));
        let mut m = ContextMenu::bar(&Fixed, vec![row(1), Entry::Separator, row(2)], 990.0, 36.0, (1024.0, 600.0));
        // As wide as the design's, inside the screen, groups set apart by a space.
        assert_eq!((m.rect.0, m.rect.1, m.rect.2, m.rect.3), (764.0, 36.0, 248.0, 94.0));
        assert_eq!(m.lit(), None);
        assert!(m.pointer(&Fixed, 800.0, 60.0));
        let lit = m.lit().unwrap();
        assert!(lit.3 < 40.0 && lit.1 < 60.0 && m.area().3 > 200.0);
        assert_eq!(m.click(&Fixed, 800.0, 100.0), Click::Item(2));
        // One with more rows than the screen has room for scrolls.
        let long = ContextMenu::bar(&Fixed, (0..40).map(row).collect(), 10.0, 36.0, (1024.0, 600.0));
        assert_eq!(long.rect.1 + long.rect.3, 588.0);
        assert!(long.max > 0.0);
    }

    #[test]
    fn shortcuts_make_room_for_themselves() {
        let one = |keys: Option<&str>| {
            let it = Item { keys: keys.map(String::from), ..Item::new(1, "A name of a row", "ui/plus") };
            ContextMenu::open(&Fixed, vec![Entry::Item(it)], (0.0, 0.0, 10.0, 10.0), (1024.0, 600.0)).rect.2
        };
        assert!(one(Some("Ctrl+N")) > one(None));
    }
}
