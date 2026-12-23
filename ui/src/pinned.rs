//! Tags, categories and topics that stay out of the way: one small button
//! opens a menu with all of them, and the ones the user pins stay at hand as a
//! single line of chips, in the user's order.
//!
//! The rule for every app (docs/lite-ui.md, "Tags"): tags are pinned by the
//! user, never proposed in bulk. Nothing is pinned at the start, and with
//! nothing pinned and no filter in use there is no row at all.
//!
//! - [`Pins`]: what the user pinned or saved, one small file per app in
//!   `~/.config/lite/pins/`, also read by its widgets and its MCP server.
//! - [`Pinned`]: the control: the button, the row and the menu (a card under
//!   the button, a sheet from the bottom in a narrow window). It takes the
//!   pointer and the keys first and says what to do with [`TagEvent`].
//!
//! ```ignore
//! // layout
//! p.tags.set_active(&p.text, active);          // the filter in use, pinned or not
//! p.tags.button = button_r;                    // beside the search field
//! p.tags.place(&p.text, (x, y, w, p.tags.row_h()));   // 0 high with no chip
//! // pointer, before the app's own hits (keys the same way)
//! let took = p.tags.pointer(&p.text, ev, cx.pointer().map(|p| (p.1, p.2)), (w, h));
//! if let Some(r) = took.mark { cx.mark_area(id, r) }
//! match took.event {
//!     Some(TagEvent::Open) => p.tags.open(&p.text, (w, h), groups, Some(query)),
//!     Some(TagEvent::Apply(t)) => ...,  Some(TagEvent::Clear(t)) => ...,
//!     Some(TagEvent::Changed) => relayout, None => {}
//! }
//! if took.used { return }
//! // paint: p.tags.paint(cv, &mut text) with the content, p.tags.paint_menu(cv, &mut text) last
//! ```
//!
//! Keys in the menu: typing searches, Up and Down move, Enter applies, Tab
//! moves to the pin and back (Enter there pins), Alt+Up and Alt+Down move a
//! pinned entry in the row, Escape closes.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use resvg::tiny_skia::{Color, FillRule, PathBuilder, Stroke, Transform};
use serde_json::{json, Value};

use crate::anim::Fades;
use crate::app::{Pointer, BTN_LEFT, BTN_RIGHT};
use crate::canvas::{clipped, fill_circle, Canvas};
use crate::chipstrip::ChipStrip;
use crate::field::{search_bar, search_parts, FieldEvent, TextField, SEARCH_H};
use crate::geom::{inflate, inside, R};
use crate::icons::IconFn;
use crate::keys::{code, Key};
use crate::menu::{Click, ContextMenu, Entry, Item};
use crate::overlay::{self, Sheet};
use crate::scroll::Scroll;
use crate::text::{Text, Weight};
use crate::{button, compact, data, i18n, icon, icons, theme, widgets};

/// The height of the row with the room under it.
pub const ROW_H: f32 = data::CHIP_H + 10.0;
/// The size of the button.
pub const BUTTON: f32 = 34.0;
const MENU_W: f32 = 300.0;
const MENU_H: f32 = 420.0;
const PAD: f32 = 6.0;
const LINE: f32 = 36.0;
const HEAD: f32 = 28.0;
const PIN: f32 = 32.0;
/// With more entries than this the menu has a search field.
const SEARCH_FROM: usize = 10;
const LONG_PRESS: Duration = Duration::from_millis(500);
const SLOP: f32 = 8.0;
/// The longest text saved as a tag.
const MAX_LABEL: usize = 60;
const MAX_PINS: usize = 60;
const UNPIN: u32 = 1;

// ---------- what is kept ----------

/// A tag as the app knows it. `id` is the app's own (`genre:jazz`); a text the
/// user saved has the id `q:<text>` ([`Tag::saved`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tag {
    pub id: String,
    pub label: String,
    /// A catalog icon name (`ui/car`), or "".
    pub icon: String,
}

impl Tag {
    pub fn new(id: impl Into<String>, label: impl Into<String>, icon: &str) -> Tag {
        Tag { id: id.into(), label: label.into(), icon: icon.into() }
    }

    /// The user's own: a search text kept as a tag.
    pub fn saved(text: &str) -> Tag {
        let text: String = text.trim().chars().take(MAX_LABEL).collect();
        Tag { id: format!("q:{text}"), label: text, icon: "ui/search".into() }
    }

    /// The text of a tag the user saved.
    pub fn text(&self) -> Option<&str> {
        self.id.strip_prefix("q:")
    }
}

/// A titled part of the menu.
#[derive(Clone, Debug, Default)]
pub struct TagGroup {
    pub title: String,
    pub tags: Vec<Tag>,
}

impl TagGroup {
    pub fn new(title: impl Into<String>, tags: Vec<Tag>) -> TagGroup {
        TagGroup { title: title.into(), tags }
    }
}

/// What the user pinned in an app, in the order of the row.
#[derive(Clone, Debug, Default)]
pub struct Pins {
    pub list: Vec<Tag>,
    file: Option<PathBuf>,
}

impl Pins {
    /// The pins of `app` (its id, `lite-music`).
    pub fn load(app: &str) -> Pins {
        Self::from_file(theme::config_dir().join("pins").join(format!("{app}.json")))
    }

    /// The pins kept in `file`.
    pub fn from_file(file: PathBuf) -> Pins {
        let mut list: Vec<Tag> = Vec::new();
        if let Some(Value::Array(a)) = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
            for v in a {
                let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
                let t = Tag { id: s("id"), label: s("label"), icon: s("icon") };
                if !t.id.is_empty() && !t.label.is_empty() && !list.iter().any(|x| x.id == t.id) {
                    list.push(t);
                }
            }
        }
        Pins { list, file: Some(file) }
    }

    pub fn save(&self) {
        let Some(file) = &self.file else { return };
        let v: Vec<Value> = self.list.iter().map(|t| json!({ "id": t.id, "label": t.label, "icon": t.icon })).collect();
        let write = || -> std::io::Result<()> {
            if let Some(d) = file.parent() {
                std::fs::create_dir_all(d)?;
            }
            let tmp = file.with_extension("tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(&v)?)?;
            std::fs::rename(tmp, file)
        };
        if let Err(e) = write() {
            eprintln!("lite-ui: {}: {e}", file.display());
        }
    }

    pub fn has(&self, id: &str) -> bool {
        self.list.iter().any(|t| t.id == id)
    }

    /// Pins `t`, or takes it off. Returns whether it is pinned now.
    pub fn toggle(&mut self, t: &Tag) -> bool {
        match self.list.iter().position(|x| x.id == t.id) {
            Some(i) => {
                self.list.remove(i);
                false
            }
            None if self.list.len() < MAX_PINS => {
                self.list.push(t.clone());
                true
            }
            None => false,
        }
    }

    /// Moves pin `from` to place `to`.
    pub fn move_to(&mut self, from: usize, to: usize) -> bool {
        if from >= self.list.len() || from == to {
            return false;
        }
        let t = self.list.remove(from);
        self.list.insert(to.min(self.list.len()), t);
        true
    }
}

/// The MCP tool every app with tags offers (`<app>_pins`): the pinned tags and
/// those there are, pin, unpin, move. `own`: whether a text can be saved.
/// The running window is told.
pub fn tool(app: &str, args: &Value, groups: &[TagGroup], own: bool) -> Result<Value, String> {
    let mut pins = Pins::load(app);
    let out = act(&mut pins, args, groups, own)?;
    if args["action"].as_str().unwrap_or("list") != "list" {
        pins.save();
        crate::app::send(app, "pins");
    }
    Ok(out)
}

fn act(pins: &mut Pins, args: &Value, groups: &[TagGroup], own: bool) -> Result<Value, String> {
    let show = |t: &Tag| json!({ "tag": t.id, "label": t.label });
    let name = args["tag"].as_str().unwrap_or("").trim();
    let low = name.to_lowercase();
    let is = |t: &Tag| t.id == name || t.label.to_lowercase() == low;
    match args["action"].as_str().unwrap_or("list") {
        "list" => {}
        "pin" => {
            let known = groups.iter().flat_map(|g| &g.tags).find(|t| is(t)).cloned();
            let t = match known {
                Some(t) => t,
                None if own && !name.is_empty() => Tag::saved(name.strip_prefix("q:").unwrap_or(name)),
                None => return Err("No such tag: action list gives them.".into()),
            };
            if !pins.has(&t.id) && !pins.toggle(&t) {
                return Err("Too many pinned tags: unpin one first.".into());
            }
        }
        "unpin" => {
            let i = pins.list.iter().position(is).ok_or("That tag is not pinned.")?;
            pins.list.remove(i);
        }
        "move" => {
            let i = pins.list.iter().position(is).ok_or("That tag is not pinned.")?;
            let to = args["position"].as_u64().filter(|p| *p > 0).ok_or("position is required, from 1.")?;
            pins.move_to(i, to as usize - 1);
        }
        a => return Err(format!("Unknown action {a}: list, pin, unpin or move.")),
    }
    let mut out = json!({ "pinned": pins.list.iter().map(show).collect::<Vec<_>>() });
    if args["action"].as_str().unwrap_or("list") == "list" {
        out["available"] = groups.iter().map(|g| json!({ "group": g.title, "tags": g.tags.iter().map(show).collect::<Vec<_>>() })).collect();
    }
    Ok(out)
}

/// The input schema of [`tool`].
pub fn tool_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": { "type": "string", "enum": ["list", "pin", "unpin", "move"], "default": "list" },
            "tag": { "type": "string", "description": "A tag's id or label from list." },
            "position": { "type": "integer", "minimum": 1, "description": "For move: the place in the row." }
        }
    })
}

/// What [`tool`] says it does.
pub const TOOL_ABOUT: &str = "The tags the user keeps pinned in the window: list them (with all there are), pin, unpin or move one. Pin only what the user asks for.";

// ---------- the control ----------

/// What the user did.
#[derive(Clone, Debug, PartialEq)]
pub enum TagEvent {
    /// The button was pressed: call [`Pinned::open`] with the groups.
    Open,
    /// Use this tag.
    Apply(Tag),
    /// Stop using this one.
    Clear(Tag),
    /// The pins changed: the row may have come or gone (lay out again).
    Changed,
    /// An action of [`Pinned::extras`] was chosen for this tag.
    Extra(u32, Tag),
}

/// What became of an input event.
#[derive(Debug, Default)]
pub struct Took {
    /// The event was the control's: the app does nothing with it.
    pub used: bool,
    pub event: Option<TagEvent>,
    /// What to repaint.
    pub mark: Option<R>,
}

impl Took {
    fn no() -> Took {
        Took::default()
    }

    fn yes(mark: Option<R>) -> Took {
        Took { used: true, event: None, mark }
    }

    fn event(e: TagEvent, mark: Option<R>) -> Took {
        Took { used: true, event: Some(e), mark }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Part {
    Button,
    Chip(u16),
    Line(u16),
    Pin(u16),
    Clear,
}

#[derive(Clone, Debug)]
enum Line {
    Head(String),
    Tag(Tag),
    /// "Save "bakery"".
    Save(String),
}

#[derive(Debug)]
struct Menu {
    groups: Vec<TagGroup>,
    /// The search of the app now, offered as a tag.
    query: String,
    own: bool,
    field: Option<TextField>,
    lines: Vec<(f32, Line)>,
    /// The line the keys are on, and whether on its pin.
    at: usize,
    on_pin: bool,
    /// Whether the keys were used: the line they are on shows.
    keys: bool,
    win: (f32, f32),
    anchor: R,
    sheet: Option<Sheet>,
    card: R,
    field_r: R,
    body: R,
    scroll: Scroll,
}

#[derive(Clone, Debug)]
struct Chip {
    tag: Tag,
    /// In use: the chip has a remove cross.
    on: bool,
    /// Its place among the pins.
    pin: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
struct Press {
    chip: usize,
    x: f32,
    at: Instant,
    /// Where in the chip it was pressed.
    grab: f32,
    dragging: bool,
}

/// The button, the row of chips and the menu.
pub struct Pinned {
    pub pins: Pins,
    app: String,
    /// Whether a text can be saved as a tag (an app that searches).
    pub own: bool,
    /// More for a tag's right-click menu, beside pin and unpin (rename a
    /// group): what the tag's id starts with, the action's id from 10, its
    /// label and icon.
    pub extras: Vec<(&'static str, u32, &'static str, &'static str)>,
    /// The button's icon (a filter).
    pub icon: IconFn,
    /// Where the button is; no size: the app has its own.
    pub button: R,
    active: Vec<Tag>,
    /// The ids there are, when the app gave all of them: a pin of one that is
    /// gone (a deleted group) does not show.
    known: Option<Vec<String>>,
    chips: Vec<Chip>,
    strip: ChipStrip,
    row: R,
    /// The scrolling view the row is in (no size: none): it takes no press
    /// outside it.
    pub view: R,
    press: Option<Press>,
    drag_x: f32,
    menu: Option<Box<Menu>>,
    ctx: Option<(ContextMenu, Tag, (f32, f32))>,
    fx: Fades<Part>,
}

impl Pinned {
    /// The control of `app` with what the user pinned before.
    pub fn new(app: &str, own: bool) -> Pinned {
        load_strings();
        Pinned::with(Pins::load(app), app, own)
    }

    fn with(pins: Pins, app: &str, own: bool) -> Pinned {
        let mut p = Pinned {
            pins,
            app: app.into(),
            own,
            extras: Vec::new(),
            icon: icons::filter,
            button: R::default(),
            active: Vec::new(),
            known: None,
            chips: Vec::new(),
            strip: ChipStrip::default(),
            row: R::default(),
            view: R::default(),
            press: None,
            drag_x: 0.0,
            menu: None,
            ctx: None,
            fx: Fades::default(),
        };
        p.build();
        p
    }

    /// Reads the pins again (the message `pins`: the MCP server changed them).
    pub fn reload(&mut self) {
        self.pins = Pins::load(&self.app);
        self.build();
    }

    /// Tells the control every tag there is: pins of others (a deleted group,
    /// another section's genres) hide until they are back. An app whose tags
    /// come later (from the network) does not call this.
    pub fn know(&mut self, groups: &[TagGroup]) {
        self.known = Some(groups.iter().flat_map(|g| g.tags.iter().map(|t| t.id.clone())).collect());
        self.names(groups);
    }

    /// Names and icons follow the app's (its language, a renamed group).
    fn names(&mut self, groups: &[TagGroup]) {
        for t in groups.iter().flat_map(|g| &g.tags) {
            if let Some(p) = self.pins.list.iter_mut().find(|p| p.id == t.id) {
                p.label.clone_from(&t.label);
                p.icon.clone_from(&t.icon);
            }
        }
        self.build();
    }

    /// The tags in use, pinned or not.
    pub fn set_active(&mut self, tags: Vec<Tag>) {
        if tags != self.active {
            self.active = tags;
            self.build();
        }
    }

    pub fn active(&self) -> &[Tag] {
        &self.active
    }

    fn build(&mut self) {
        self.chips.clear();
        let shown = |t: &Tag| t.text().is_some() || self.known.as_ref().is_none_or(|k| k.contains(&t.id));
        self.chips.extend(self.active.iter().filter(|a| !self.pins.has(&a.id)).map(|a| Chip { tag: a.clone(), on: true, pin: None }));
        for (i, t) in self.pins.list.iter().enumerate().filter(|(_, t)| shown(t)) {
            self.chips.push(Chip { tag: t.clone(), on: self.active.iter().any(|a| a.id == t.id), pin: Some(i) });
        }
    }

    /// What the row needs: [`ROW_H`], or nothing with no chip to show.
    pub fn row_h(&self) -> f32 {
        if self.chips.is_empty() {
            0.0
        } else {
            ROW_H
        }
    }

    /// Lays the chips along `r` (from its top, one line).
    pub fn place(&mut self, text: &Text, r: R) {
        self.row = (r.0, r.1, r.2, if self.chips.is_empty() { 0.0 } else { data::CHIP_H });
        self.strip.layout(self.chips.iter().map(|c| chip_w(text, c).min(r.2)), r.2);
    }

    /// Moves the placed row (a page that scrolls).
    pub fn shift_to(&mut self, y: f32) {
        self.row.1 = y;
    }

    pub fn row(&self) -> R {
        self.row
    }

    pub fn is_open(&self) -> bool {
        self.menu.is_some() || self.ctx.is_some()
    }

    fn whole(&self) -> Option<R> {
        self.menu.as_ref().map(|m| m.win).or(self.ctx.as_ref().map(|c| c.2)).map(|w| (0.0, 0.0, w.0, w.1))
    }

    /// Opens the menu under the button (or `anchor`, when the button is the
    /// app's own), with `groups` and, to save it, the search of the app now.
    pub fn open(&mut self, text: &Text, win: (f32, f32), anchor: Option<R>, groups: Vec<TagGroup>, query: &str) {
        self.names(&groups);
        let n: usize = groups.iter().map(|g| g.tags.len()).sum::<usize>() + self.pins.list.iter().filter(|t| t.text().is_some()).count();
        let mut groups = groups;
        let own: Vec<Tag> = self.pins.list.iter().filter(|t| t.text().is_some()).cloned().collect();
        if !own.is_empty() {
            groups.insert(0, TagGroup::new(i18n::t("lite.pinned.yours"), own));
        }
        let field = (self.own || n > SEARCH_FROM).then(|| {
            let mut f = TextField::new("");
            f.max_len = MAX_LABEL;
            f.focused = true;
            f
        });
        let mut m = Menu {
            groups,
            query: query.trim().chars().take(MAX_LABEL).collect(),
            own: self.own,
            field,
            lines: Vec::new(),
            at: 0,
            on_pin: false,
            keys: false,
            win,
            anchor: anchor.unwrap_or(self.button),
            sheet: None,
            card: R::default(),
            field_r: R::default(),
            body: R::default(),
            scroll: Scroll::default(),
        };
        m.list();
        m.place();
        let _ = text;
        self.menu = Some(Box::new(m));
        self.press = None;
        self.fx.reset();
    }

    pub fn close(&mut self) {
        self.menu = None;
        self.ctx = None;
        self.fx.reset();
    }

    /// The window changed size.
    pub fn resize(&mut self, win: (f32, f32)) {
        self.ctx = None;
        if let Some(m) = &mut self.menu {
            m.win = win;
            m.anchor = if self.button.2 > 0.0 { self.button } else { m.anchor };
            m.place();
        }
    }

    // ---------- input ----------

    fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        if let Some(m) = &self.menu {
            if let Some(f) = &m.field {
                if search_parts(m.field_r, !f.is_empty()).clear.is_some_and(|c| inside(c, x, y)) {
                    return Some(Part::Clear);
                }
            }
            if !inside(m.body, x, y) {
                return None;
            }
            return (0..m.lines.len()).find(|&i| inside(m.line_r(i), x, y)).and_then(|i| match m.lines[i].1 {
                Line::Head(_) => None,
                Line::Tag(_) if inside(m.pin_r(i), x, y) => Some(Part::Pin(i as u16)),
                _ => Some(Part::Line(i as u16)),
            });
        }
        if self.button.2 > 0.0 && inside(self.button, x, y) {
            return Some(Part::Button);
        }
        if self.on_row(x, y) {
            return self.strip.visible(self.row).find(|(_, r)| inside(*r, x, y)).map(|(i, _)| Part::Chip(i as u16));
        }
        None
    }

    fn on_row(&self, x: f32, y: f32) -> bool {
        self.row.3 > 0.0 && inside(self.row, x, y) && (self.view.2 <= 0.0 || inside(self.view, x, y))
    }

    fn part_r(&self, p: Part) -> R {
        match (p, &self.menu) {
            (Part::Button, _) => self.button,
            (Part::Chip(i), _) => self.strip.rect(i as usize, self.row),
            (Part::Line(i) | Part::Pin(i), Some(m)) => m.line_r(i as usize),
            (Part::Clear, Some(m)) => m.field_r,
            _ => R::default(),
        }
    }

    fn hover(&mut self, h: Option<Part>) -> Option<R> {
        let changed = self.fx.hover(h);
        changed.into_iter().map(|p| inflate(self.part_r(p), 2.0)).reduce(join)
    }

    /// Hands the control a pointer event (`at`: where the pointer is, for the
    /// wheel). With the menu open everything is the control's.
    pub fn pointer(&mut self, text: &Text, ev: Pointer, at: Option<(f32, f32)>, win: (f32, f32)) -> Took {
        if let Some((c, tag, w)) = &mut self.ctx {
            let all = Some((0.0, 0.0, w.0, w.1));
            return match ev {
                Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                    let moved = c.pointer(text, x, y);
                    Took::yes(moved.then(|| c.area()))
                }
                Pointer::Press { x, y, .. } => match c.click(text, x, y) {
                    Click::Item(UNPIN) => {
                        let t = tag.clone();
                        self.ctx = None;
                        self.pins.toggle(&t);
                        self.changed(all)
                    }
                    Click::Item(id) => {
                        let t = tag.clone();
                        self.close();
                        Took::event(TagEvent::Extra(id, t), all)
                    }
                    Click::Inside => Took::yes(None),
                    _ => {
                        self.ctx = None;
                        Took::yes(all)
                    }
                },
                _ => Took::yes(None),
            };
        }
        if self.menu.is_some() {
            return self.menu_pointer(text, ev, at);
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if self.press.is_some() {
                    return Took::yes(self.drag(text, x));
                }
                let h = self.part_at(x, y);
                let mark = self.hover(h);
                Took { used: false, event: None, mark }
            }
            Pointer::Leave => Took { used: false, event: None, mark: self.hover(None) },
            Pointer::Scroll { dy } => match at {
                Some((x, y)) if self.on_row(x, y) && self.strip.wheel(dy) => Took::yes(Some(self.row)),
                _ => Took::no(),
            },
            Pointer::Press { button, x, y } => {
                let Some(p) = self.part_at(x, y) else { return Took::no() };
                match p {
                    Part::Button if button == BTN_LEFT => {
                        crate::app::trace_input(format_args!("acted tags button"));
                        Took::event(TagEvent::Open, Some((0.0, 0.0, win.0, win.1)))
                    }
                    Part::Chip(i) => {
                        let i = i as usize;
                        if button == BTN_LEFT {
                            let r = self.strip.rect(i, self.row);
                            self.press = Some(Press { chip: i, x, at: Instant::now(), grab: x - r.0, dragging: false });
                            Took::yes(None)
                        } else if button == BTN_RIGHT {
                            Took::yes(self.chip_menu(text, i, win))
                        } else {
                            Took::yes(None)
                        }
                    }
                    _ => Took::yes(None),
                }
            }
            Pointer::Release { button: BTN_LEFT, .. } => {
                let Some(p) = self.press.take() else { return Took::no() };
                if p.dragging {
                    self.place(text, (self.row.0, self.row.1, self.row.2, ROW_H));
                    self.pins.save();
                    return Took::yes(Some(self.row));
                }
                let Some(c) = self.chips.get(p.chip).cloned() else { return Took::yes(None) };
                crate::app::trace_input(format_args!("acted tag {}", c.tag.id));
                Took::event(if c.on { TagEvent::Clear(c.tag) } else { TagEvent::Apply(c.tag) }, Some(self.row))
            }
            _ => Took::no(),
        }
    }

    fn changed(&mut self, mark: Option<R>) -> Took {
        self.pins.save();
        self.build();
        Took::event(TagEvent::Changed, mark)
    }

    /// The menu of a chip: right click or a long press.
    fn chip_menu(&mut self, text: &Text, i: usize, win: (f32, f32)) -> Option<R> {
        let tag = self.chips.get(i)?.tag.clone();
        self.tag_menu(text, tag, self.strip.rect(i, self.row), win)
    }

    fn tag_menu(&mut self, text: &Text, tag: Tag, anchor: R, win: (f32, f32)) -> Option<R> {
        let label = i18n::t(if self.pins.has(&tag.id) { "lite.pinned.unpin" } else { "lite.pinned.pin" });
        let mut entries = vec![Entry::Item(Item { id: UNPIN, label: label.into(), ..Item::default() })];
        entries.extend(self.extras.iter().filter(|x| tag.id.starts_with(x.0)).map(|(_, id, l, icon)| Entry::Item(Item::new(*id, *l, icon))));
        let menu = ContextMenu::open(text, entries, anchor, win);
        let area = menu.area();
        self.ctx = Some((menu, tag, win));
        Some(area)
    }

    fn drag(&mut self, text: &Text, x: f32) -> Option<R> {
        let mut p = self.press?;
        if self.chips.get(p.chip)?.pin.is_none() || (!p.dragging && (x - p.x).abs() <= SLOP) {
            return None;
        }
        p.dragging = true;
        self.drag_x = x - p.grab;
        // At an edge the row follows.
        if x < self.row.0 + 24.0 {
            self.strip.wheel(-24.0);
        } else if x > self.row.0 + self.row.2 - 24.0 {
            self.strip.wheel(24.0);
        }
        // Past the middle of a neighbour: they change places.
        let mid = |r: R| r.0 + r.2 / 2.0;
        let w = self.strip.rect(p.chip, self.row).2;
        let other = if p.chip > 0 && self.drag_x < mid(self.strip.rect(p.chip - 1, self.row)) {
            p.chip - 1
        } else if p.chip + 1 < self.chips.len() && self.drag_x + w > mid(self.strip.rect(p.chip + 1, self.row)) {
            p.chip + 1
        } else {
            p.chip
        };
        if let (Some(a), Some(b), true) = (self.chips[p.chip].pin, self.chips[other].pin, other != p.chip) {
            self.pins.move_to(a, b);
            self.build();
            p.chip = other;
            self.strip.layout(self.chips.iter().map(|c| chip_w(text, c).min(self.row.2)), self.row.2);
        }
        self.press = Some(p);
        Some(self.row)
    }

    fn menu_pointer(&mut self, text: &Text, ev: Pointer, at: Option<(f32, f32)>) -> Took {
        let whole = self.whole();
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.part_at(x, y);
                let mut mark = self.hover(h);
                if let Some(m) = self.menu.as_mut().filter(|m| m.keys && h.is_some()) {
                    m.keys = false;
                    mark = Some(m.card);
                }
                Took::yes(mark)
            }
            Pointer::Leave => Took::yes(self.hover(None)),
            Pointer::Scroll { dy } => {
                let m = self.menu.as_mut().expect("open");
                let moved = at.is_some_and(|(x, y)| inside(m.card, x, y)) && m.scroll.by(dy);
                Took::yes(moved.then_some(m.body))
            }
            Pointer::Press { button: BTN_LEFT, x, y } => match self.part_at(x, y) {
                Some(Part::Line(i)) => self.choose(i as usize),
                Some(Part::Pin(i)) => self.pin_line(i as usize),
                Some(Part::Clear) => {
                    let m = self.menu.as_mut().expect("open");
                    if let Some(f) = &mut m.field {
                        f.set("");
                    }
                    m.list();
                    m.place();
                    Took::yes(whole)
                }
                _ => {
                    let m = self.menu.as_mut().expect("open");
                    if !inside(m.card, x, y) {
                        self.close();
                        return Took::yes(whole);
                    }
                    if let Some(f) = m.field.as_mut().filter(|_| inside(m.field_r, x, y)) {
                        let r = search_parts(m.field_r, !f.is_empty()).field;
                        f.click(text, r, x, 13.5);
                    }
                    Took::yes(Some(m.card))
                }
            },
            Pointer::Press { button: BTN_RIGHT, x, y } => {
                let Some(Part::Line(i) | Part::Pin(i)) = self.part_at(x, y) else { return Took::yes(None) };
                let m = self.menu.as_ref().expect("open");
                let win = m.win;
                match m.lines[i as usize].1.clone() {
                    Line::Tag(t) => Took::yes(self.tag_menu(text, t, (x, y, 1.0, 1.0), win)),
                    _ => Took::yes(None),
                }
            }
            _ => Took::yes(None),
        }
    }

    /// Applies line `i` of the menu; "Save" keeps the text as a tag first.
    fn choose(&mut self, i: usize) -> Took {
        let whole = self.whole();
        let Some(line) = self.menu.as_ref().and_then(|m| m.lines.get(i)).map(|l| l.1.clone()) else { return Took::yes(None) };
        let tag = match line {
            Line::Head(_) => return Took::yes(None),
            Line::Tag(t) => t,
            Line::Save(s) => {
                let t = Tag::saved(&s);
                if !self.pins.has(&t.id) {
                    self.pins.toggle(&t);
                    self.pins.save();
                    self.build();
                }
                t
            }
        };
        crate::app::trace_input(format_args!("acted tag {}", tag.id));
        self.close();
        Took::event(TagEvent::Apply(tag), whole)
    }

    fn pin_line(&mut self, i: usize) -> Took {
        let whole = self.whole();
        let Some(Line::Tag(t)) = self.menu.as_ref().and_then(|m| m.lines.get(i)).map(|l| l.1.clone()) else { return Took::yes(None) };
        self.pins.toggle(&t);
        crate::app::trace_input(format_args!("acted pin {}", t.id));
        self.changed(whole)
    }

    /// Hands the control a key: `None` with the menu closed.
    pub fn key(&mut self, k: Key) -> Option<Took> {
        let whole = self.whole();
        if self.ctx.is_some() {
            self.ctx = None;
            return Some(Took::yes(whole));
        }
        let m = self.menu.as_mut()?;
        let step = |m: &mut Menu, d: i32| {
            let n = m.lines.len() as i32;
            let mut i = m.at as i32;
            for _ in 0..n {
                i = (i + d).rem_euclid(n);
                if !matches!(m.lines[i as usize].1, Line::Head(_)) {
                    break;
                }
            }
            m.at = i.max(0) as usize;
            m.keys = true;
            let (y, _) = m.lines.get(m.at).cloned().unwrap_or((0.0, Line::Head(String::new())));
            m.scroll.reveal(if m.at <= 1 { 0.0 } else { y }, y + LINE);
        };
        let took = match k.code {
            code::ESC => {
                self.close();
                Took::yes(whole)
            }
            code::DOWN | code::UP if k.alt => {
                let Some((_, Line::Tag(t))) = m.lines.get(m.at) else { return Some(Took::yes(None)) };
                let Some(i) = self.pins.list.iter().position(|p| p.id == t.id) else { return Some(Took::yes(None)) };
                let to = if k.code == code::UP { i.saturating_sub(1) } else { (i + 1).min(self.pins.list.len() - 1) };
                if !self.pins.move_to(i, to) {
                    return Some(Took::yes(None));
                }
                self.changed(whole)
            }
            code::DOWN => {
                let first = !m.keys;
                if !(first && matches!(m.lines.get(m.at), Some((_, Line::Tag(_) | Line::Save(_))))) {
                    step(m, 1);
                }
                m.keys = true;
                Took::yes(Some(m.card))
            }
            code::UP => {
                step(m, -1);
                Took::yes(Some(m.card))
            }
            code::TAB => {
                m.on_pin = !m.on_pin;
                m.keys = true;
                Took::yes(Some(m.card))
            }
            code::ENTER => {
                let (at, pin) = (m.at, m.on_pin);
                if pin {
                    self.pin_line(at)
                } else {
                    self.choose(at)
                }
            }
            _ => match m.field.as_mut().map(|f| f.key(k)) {
                Some(FieldEvent::Changed) => {
                    m.list();
                    m.place();
                    Took::yes(whole)
                }
                _ => Took::yes(Some(m.field_r)),
            },
        };
        Some(took)
    }

    // ---------- time ----------

    /// Once per loop turn: fades, glides, a long press. What to repaint.
    pub fn tick(&mut self, text: &Text, win: (f32, f32)) -> Option<R> {
        let mut out = self.fx.running().into_iter().map(|p| inflate(self.part_r(p), 2.0)).reduce(join);
        if self.strip.running() {
            out = Some(out.map_or(self.row, |r| join(r, self.row)));
        }
        if let Some(m) = self.menu.as_ref().filter(|m| m.scroll.running()) {
            out = Some(m.card);
        }
        if let Some(p) = self.press.filter(|p| !p.dragging && p.at.elapsed() >= LONG_PRESS) {
            if let Some(r) = self.chip_menu(text, p.chip, win) {
                self.press = None;
                out = Some(out.map_or(r, |o| join(o, r)));
            }
        }
        out
    }

    pub fn animating(&self) -> bool {
        self.strip.running() || self.menu.as_ref().is_some_and(|m| m.scroll.running()) || self.fx.moving()
    }

    /// When the loop must turn again by itself (a long press).
    pub fn wake_in(&self) -> Option<Duration> {
        let p = self.press.filter(|p| !p.dragging)?;
        Some(LONG_PRESS.saturating_sub(p.at.elapsed()) + Duration::from_millis(1))
    }

    // ---------- painting ----------

    /// The button and the row, over a ground of the panel's color.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text) {
        self.paint_button(cv);
        self.paint_row(cv, text);
    }

    pub fn paint_button(&self, cv: &mut Canvas) {
        let b = self.button;
        if b.2 <= 0.0 || !cv.visible(b.0, b.1, b.2, b.3) {
            return;
        }
        let th = theme::current();
        let open = self.menu.is_some();
        let (cx, cy) = (b.0 + b.2 / 2.0, b.1 + b.3 / 2.0);
        button::tool_button(cv, cx, cy, b.2, self.icon, th.color(if open { "palette.accent" } else { "palette.muted" }), self.fx.get(Part::Button));
        if !self.active.is_empty() {
            fill_circle(cv, cx + 8.0, cy - 8.0, 3.5, th.color("palette.accent"));
        }
    }

    pub fn paint_row(&self, cv: &mut Canvas, text: &mut Text) {
        let v = self.row;
        if v.3 <= 0.0 || !cv.visible(v.0, v.1, v.2, v.3) {
            return;
        }
        let dragged = self.press.filter(|p| p.dragging).map(|p| p.chip);
        clipped(cv, v, |cv| {
            for (i, r) in self.strip.visible(v).filter(|(i, _)| Some(*i) != dragged) {
                self.paint_chip(cv, text, i, r);
            }
            self.strip.paint_fades(cv, v, theme::current().color("palette.panel"));
            if let Some(i) = dragged {
                let r = self.strip.rect(i, v);
                let x = self.drag_x.clamp(v.0, (v.0 + v.2 - r.2).max(v.0));
                crate::canvas::fill_rrect(cv, x, r.1, r.2, r.3, r.3 / 2.0, crate::color::fade(theme::current().color("palette.panel"), 1.0));
                self.paint_chip(cv, text, i, (x, r.1, r.2, r.3));
            }
        });
    }

    fn paint_chip(&self, cv: &mut Canvas, text: &mut Text, i: usize, r: R) {
        let c = &self.chips[i];
        let h = self.fx.get(Part::Chip(i as u16));
        let label = if chip_w(text, c) > r.2 { text.fit(&c.tag.label, 13.0, Weight::Medium, r.2 - 40.0) } else { c.tag.label.clone() };
        data::chip(cv, text, r, &label, None, c.on, h, c.on.then_some(h));
    }

    /// The menu, over everything.
    pub fn paint_menu(&self, cv: &mut Canvas, text: &mut Text) {
        self.paint_list(cv, text);
        if let Some((c, _, _)) = &self.ctx {
            c.paint(cv, text);
        }
    }

    fn paint_list(&self, cv: &mut Canvas, text: &mut Text) {
        let Some(m) = &self.menu else { return };
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        match &m.sheet {
            Some(s) => s.paint(cv, m.win),
            None => {
                widgets::card(cv, m.card, th.num("style.control_radius") + 2.0, th.color("palette.panel"));
                crate::access::add(cv, m.card, || crate::access::Info::new(crate::access::Role::Dialog, ""));
            }
        }
        if let Some(f) = &m.field {
            search_bar(cv, text, m.field_r, f, i18n::t(if m.own { "lite.pinned.find" } else { "lite.pinned.search" }), 0.0, self.fx.get(Part::Clear));
        }
        let b = m.body;
        clipped(cv, b, |cv| {
            for (i, (_, line)) in m.lines.iter().enumerate() {
                let r = m.line_r(i);
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let cy = r.1 + r.3 / 2.0;
                let here = m.keys && m.at == i;
                match line {
                    Line::Head(s) => {
                        text.draw_fit(cv, s, r.0 + 10.0, r.1 + 18.0, 12.0, Weight::Medium, muted, r.2 - 20.0);
                    }
                    Line::Save(s) => {
                        data::row_hover(cv, r, if here { 1.0 } else { self.fx.get(Part::Line(i as u16)) });
                        icon::draw(cv, "ui/plus", r.0 + 19.0, cy, 16.0, accent);
                        let label = i18n::tf("lite.pinned.save", &[("text", s)]);
                        text.draw_fit(cv, &label, r.0 + 38.0, (cy + 5.0).round(), 13.5, Weight::Regular, accent, r.2 - 48.0);
                    }
                    Line::Tag(t) => {
                        let on = self.active.iter().any(|a| a.id == t.id);
                        if on {
                            crate::canvas::fill_rrect(cv, r.0, r.1, r.2, r.3, 8.0, data::selected_fill());
                        }
                        let (l, p) = (self.fx.get(Part::Line(i as u16)), self.fx.get(Part::Pin(i as u16)));
                        data::row_hover(cv, r, if here && !m.on_pin { 1.0 } else { l.max(p) });
                        let mut x = r.0 + 10.0;
                        if !t.icon.is_empty() {
                            icon::draw(cv, &t.icon, x + 9.0, cy, 16.0, if on { accent } else { muted });
                            x += 28.0;
                        }
                        text.draw_fit(cv, &t.label, x, (cy + 5.0).round(), 13.5, Weight::Regular, if on { accent } else { fg }, r.0 + r.2 - PIN - 8.0 - x);
                        let pr = m.pin_r(i);
                        let (px, pinned) = (pr.0 + pr.2 / 2.0, self.pins.has(&t.id));
                        button::icon_button(cv, px, cy, PIN - 4.0, if here && m.on_pin { 1.0 } else { p });
                        pushpin(cv, px, cy, 15.0, if pinned { accent } else { muted }, pinned);
                    }
                }
            }
        });
        m.scroll.paint_bar(cv, b);
        if m.lines.is_empty() {
            text.draw_center(cv, i18n::t("lite.pinned.none"), b.0 + b.2 / 2.0, b.1 + 26.0, 13.0, Weight::Regular, muted);
        }
    }
}

fn chip_w(text: &Text, c: &Chip) -> f32 {
    data::chip_width(text, &c.tag.label, false, c.on)
}

fn join(a: R, b: R) -> R {
    if a.2 <= 0.0 {
        return b;
    }
    if b.2 <= 0.0 {
        return a;
    }
    let (x, y) = (a.0.min(b.0), a.1.min(b.1));
    (x, y, (a.0 + a.2).max(b.0 + b.2) - x, (a.1 + a.3).max(b.1 + b.3) - y)
}

impl Menu {
    /// The lines: what was typed as a new tag, then the groups that match.
    fn list(&mut self) {
        let typed = self.field.as_ref().map(|f| f.text().trim().to_string()).unwrap_or_default();
        let low = typed.to_lowercase();
        self.lines.clear();
        let mut y = 0.0;
        let mut put = |lines: &mut Vec<(f32, Line)>, l: Line| {
            let h = if matches!(l, Line::Head(_)) { HEAD } else { LINE };
            lines.push((y, l));
            y += h;
        };
        let offer = if typed.is_empty() { &self.query } else { &typed };
        let there = |s: &str| self.groups.iter().flat_map(|g| &g.tags).any(|t| t.label.to_lowercase() == s.to_lowercase());
        let save = (self.own && !offer.is_empty() && !there(offer)).then(|| offer.clone());
        // What the app searches now comes first, what is typed here last.
        if let Some(s) = save.clone().filter(|_| typed.is_empty()) {
            put(&mut self.lines, Line::Save(s));
        }
        for g in &self.groups {
            let mut head = !g.title.is_empty();
            for t in g.tags.iter().filter(|t| low.is_empty() || t.label.to_lowercase().contains(&low)) {
                if std::mem::take(&mut head) {
                    put(&mut self.lines, Line::Head(g.title.clone()));
                }
                put(&mut self.lines, Line::Tag(t.clone()));
            }
        }
        if let Some(s) = save.filter(|_| !typed.is_empty()) {
            put(&mut self.lines, Line::Save(s));
        }
        self.at = self.lines.iter().position(|l| !matches!(l.1, Line::Head(_))).unwrap_or(0);
        self.on_pin = false;
        self.scroll.reset();
    }

    fn height(&self) -> f32 {
        self.lines.last().map_or(LINE, |(y, l)| y + if matches!(l, Line::Head(_)) { HEAD } else { LINE })
    }

    fn place(&mut self) {
        let top = if self.field.is_some() { SEARCH_H + 8.0 } else { 0.0 };
        // Typing shortens the list, not the card: it would jump under the pointer.
        let full: f32 = self.groups.iter().map(|g| g.tags.len() as f32 * LINE + if g.title.is_empty() { 0.0 } else { HEAD }).sum::<f32>() + if self.own { LINE } else { 0.0 };
        let want = full.max(LINE * 2.0) + top;
        let r = if compact::is_compact(self.win.0) {
            let s = Sheet::place(self.win, want);
            self.card = s.card;
            self.sheet = Some(s);
            s.body
        } else {
            let h = (want + 2.0 * PAD).min(MENU_H).min(self.win.1 - 16.0);
            self.card = overlay::popover(self.anchor, MENU_W.min(self.win.0 - 16.0), h, self.win);
            self.sheet = None;
            let c = self.card;
            (c.0 + PAD, c.1 + PAD, c.2 - 2.0 * PAD, c.3 - 2.0 * PAD)
        };
        self.field_r = if top > 0.0 { (r.0, r.1, r.2, SEARCH_H) } else { R::default() };
        self.body = (r.0, r.1 + top, r.2, (r.3 - top).max(0.0));
        self.scroll.layout(self.height(), self.body.3);
    }

    fn line_r(&self, i: usize) -> R {
        let Some((y, l)) = self.lines.get(i) else { return R::default() };
        (self.body.0, self.body.1 + y - self.scroll.offset(), self.body.2, if matches!(l, Line::Head(_)) { HEAD } else { LINE })
    }

    fn pin_r(&self, i: usize) -> R {
        let r = self.line_r(i);
        (r.0 + r.2 - PIN - 6.0, r.1 + 2.0, PIN, r.3 - 4.0)
    }
}

/// A push pin, leaning; filled when something is pinned.
fn pushpin(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color, filled: bool) {
    let mut pb = PathBuilder::new();
    // On a 24 px grid, upright: the head, the body, the collar.
    for (i, (x, y)) in [(-5.0, -10.0), (5.0, -10.0), (5.0, -7.5), (3.5, -7.5), (3.5, -1.5), (7.0, 2.5), (7.0, 4.0), (-7.0, 4.0), (-7.0, 2.5), (-3.5, -1.5), (-3.5, -7.5), (-5.0, -7.5)].into_iter().enumerate() {
        if i == 0 {
            pb.move_to(x, y)
        } else {
            pb.line_to(x, y)
        }
    }
    pb.close();
    let Some(body) = pb.finish() else { return };
    let mut pb = PathBuilder::new();
    pb.move_to(0.0, 4.0);
    pb.line_to(0.0, 11.0);
    let Some(needle) = pb.finish() else { return };
    let k = s / 24.0 * 1.15;
    let t = Transform::from_scale(k, k).post_rotate(40.0).post_translate(cx, cy);
    let paint = crate::canvas::paint(c);
    let stroke = Stroke { width: 1.9, line_cap: resvg::tiny_skia::LineCap::Round, line_join: resvg::tiny_skia::LineJoin::Round, ..Stroke::default() };
    if filled {
        cv.fill_path(&body, &paint, FillRule::Winding, t, None);
    }
    cv.stroke_path(&body, &paint, &stroke, t, None);
    cv.stroke_path(&needle, &paint, &stroke, t, None);
}

// ---------- strings ----------

macro_rules! catalogs {
    ($($c:literal)*) => { &[$(($c, include_str!(concat!("../i18n/pinned/", $c, ".json")))),*] };
}
const EN: &str = include_str!("../i18n/pinned/en.json");
const CATALOGS: &[(&str, &str)] = catalogs!("bg" "cs" "da" "de" "el" "es" "et" "fi" "fr" "ga" "hr" "hu" "it" "lt" "lv" "mt" "nl" "pl" "pt" "ro" "ru" "sk" "sl" "sv" "uk");

fn load_strings() {
    let lang = i18n::language();
    i18n::load_str(EN, CATALOGS.iter().find(|(c, _)| *c == lang).map(|(_, s)| *s));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(n: usize) -> Vec<TagGroup> {
        vec![TagGroup::new("Genres", (0..n).map(|i| Tag::new(format!("g:{i}"), format!("Genre {i}"), "")).collect())]
    }

    fn control(own: bool) -> Pinned {
        Pinned::with(Pins::default(), "test", own)
    }

    fn key(c: u32) -> Key {
        Key { code: c, ch: None, letter: None, ctrl: false, shift: false, alt: false }
    }

    const WIN: (f32, f32) = (1024.0, 600.0);

    #[test]
    fn nothing_pinned_takes_no_room_and_the_filter_in_use_always_shows() {
        let mut p = control(false);
        assert_eq!(p.row_h(), 0.0);
        p.set_active(vec![Tag::new("g:1", "Jazz", "")]);
        assert_eq!(p.row_h(), ROW_H);
        let text = Text::new();
        p.place(&text, (0.0, 0.0, 300.0, ROW_H));
        p.pointer(&text, Pointer::Press { button: BTN_LEFT, x: 10.0, y: 10.0 }, None, WIN);
        let t = p.pointer(&text, Pointer::Release { button: BTN_LEFT, x: 10.0, y: 10.0 }, None, WIN);
        assert_eq!(t.event, Some(TagEvent::Clear(Tag::new("g:1", "Jazz", ""))));
    }

    #[test]
    fn keys_choose_pin_and_save() {
        let text = Text::new();
        let mut p = control(true);
        p.open(&text, WIN, None, tags(3), "");
        // The first tag, then the second.
        p.key(key(code::DOWN));
        p.key(key(code::DOWN));
        p.key(key(code::TAB));
        assert_eq!(p.key(key(code::ENTER)).unwrap().event, Some(TagEvent::Changed));
        assert!(p.pins.has("g:1") && p.is_open());
        p.key(key(code::TAB));
        assert_eq!(p.key(key(code::ENTER)).unwrap().event, Some(TagEvent::Apply(Tag::new("g:1", "Genre 1", ""))));
        assert!(!p.is_open());
        // A text of the user's.
        p.open(&text, WIN, None, tags(3), "");
        for ch in "bakery".chars() {
            p.key(Key { code: 0, ch: Some(ch), letter: Some(ch), ctrl: false, shift: false, alt: false });
        }
        let t = p.key(key(code::ENTER)).unwrap();
        assert_eq!(t.event, Some(TagEvent::Apply(Tag::saved("bakery"))));
        assert_eq!(p.pins.list.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), ["Genre 1", "bakery"]);
        assert_eq!(p.pins.list[1].text(), Some("bakery"));
    }

    #[test]
    fn a_drag_changes_the_order_and_is_no_click() {
        let text = Text::new();
        let mut p = control(false);
        for t in &tags(3)[0].tags {
            p.pins.toggle(t);
        }
        p.build();
        p.place(&text, (0.0, 0.0, 600.0, ROW_H));
        let (a, b) = (p.strip.rect(0, p.row), p.strip.rect(1, p.row));
        p.pointer(&text, Pointer::Press { button: BTN_LEFT, x: a.0 + 5.0, y: 5.0 }, None, WIN);
        p.pointer(&text, Pointer::Motion { x: b.0 + b.2 / 2.0, y: 5.0 }, None, WIN);
        let t = p.pointer(&text, Pointer::Release { button: BTN_LEFT, x: b.0, y: 5.0 }, None, WIN);
        assert_eq!(t.event, None);
        assert_eq!(p.pins.list.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["g:1", "g:0", "g:2"]);
    }

    #[test]
    fn a_right_click_unpins_and_gone_tags_hide() {
        let text = Text::new();
        let mut p = control(false);
        p.pins.toggle(&Tag::new("g:1", "Jazz", ""));
        p.pins.toggle(&Tag::new("g:9", "Gone", ""));
        p.know(&tags(3));
        assert_eq!(p.chips.len(), 1, "g:9 is not there any more");
        assert_eq!(p.chips[0].tag.label, "Genre 1", "the name follows the app's");
        p.place(&text, (0.0, 100.0, 600.0, ROW_H));
        p.pointer(&text, Pointer::Press { button: BTN_RIGHT, x: 5.0, y: 105.0 }, None, WIN);
        let r = p.ctx.as_ref().unwrap().0.row_rect(0).unwrap();
        let t = p.pointer(&text, Pointer::Press { button: BTN_LEFT, x: r.0 + 5.0, y: r.1 + 5.0 }, None, WIN);
        assert_eq!(t.event, Some(TagEvent::Changed));
        assert_eq!(p.row_h(), 0.0);
    }

    #[test]
    fn a_sheet_in_a_narrow_window_a_search_field_with_many() {
        let text = Text::new();
        let mut p = control(false);
        p.open(&text, (400.0, 700.0), None, tags(30), "");
        let m = p.menu.as_ref().unwrap();
        assert!(m.sheet.is_some() && m.field.is_some() && m.scroll.scrolls());
        p.open(&text, WIN, Some((900.0, 10.0, 34.0, 34.0)), tags(4), "");
        let m = p.menu.as_ref().unwrap();
        assert!(m.sheet.is_none() && m.field.is_none());
        assert!(m.card.0 + m.card.2 <= WIN.0 && m.card.1 + m.card.3 <= WIN.1);
    }

    #[test]
    fn the_tool_pins_and_the_file_keeps_the_order() {
        let file = std::env::temp_dir().join(format!("lite-pins-{}.json", std::process::id()));
        let mut p = Pins::from_file(file.clone());
        let g = tags(3);
        act(&mut p, &json!({ "action": "pin", "tag": "genre 2" }), &g, true).unwrap();
        act(&mut p, &json!({ "action": "pin", "tag": "bakery" }), &g, true).unwrap();
        assert!(act(&mut p, &json!({ "action": "pin", "tag": "x" }), &g, false).is_err());
        act(&mut p, &json!({ "action": "move", "tag": "bakery", "position": 1 }), &g, true).unwrap();
        p.save();
        let q = Pins::from_file(file.clone());
        assert_eq!(q.list.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["q:bakery", "g:2"]);
        let _ = std::fs::remove_file(file);
    }
}
