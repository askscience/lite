//! Window chrome: the window controls at the start of a window's title or
//! toolbar row, and the window menu other programs ask a window for.
//!
//! LiteAura: `tiles.js` `ensureWindowChrome` (`.tile-header` with
//! `.tile-header-controls`, merged into the plugin's window bar) and
//! `hudWindowMenu.js` (the focused window's menu in the top bar).
//!
//! **Controls.** Close and Full screen, on the left, in that order. The runtime
//! ([`crate::app`]) paints them over the app's header and runs them: Close calls
//! the app's `close_requested` (its normal close path), Full screen asks the
//! compositor for full screen (`xdg_toplevel.set_fullscreen`) and the button
//! follows the state the compositor configures. An app only says where its
//! header row is (`Cx::set_window_controls(id, Some(center_y))`) and starts its
//! own header [`INSET`] px from the left edge. Narrow (compact) windows keep
//! both: they are icons already. LiteAura's third control, Focus, narrows the
//! assistant to the focused plugins; Lite has no such mode, so it is left out.
//!
//! **Window menu.** The top bar shows the focused window's menus. A Lite app
//! publishes them through its message socket:
//!
//! ```text
//! bar ──app-menu watch lite-bar──► lite-notes    (the window took the focus)
//! lite-notes ──app-menu items lite-notes <json>──► lite-bar
//! lite-notes ──app-menu items lite-notes <json>──► lite-bar   (they changed)
//! bar ──app-menu run 7──► lite-notes             (App::window_menu_run)
//! bar ──app-menu unwatch──► lite-notes           (another window has the focus)
//! ```
//!
//! While it is watched, the runtime builds the entries again after input,
//! messages and results, [`SETTLE`] later at most, and sends them only when they
//! differ. An app nobody watches builds nothing. `app-menu ask lite-bar` is
//! answered once (the bar's single menu asks when it opens).
//!
//! The entries are one flat list; each says where it goes with a [`Spot`]: its
//! menu ([`Title`]), a submenu, its shortcut, a line before it ([`arrange`]
//! gives a whole list its spots). [`tree`] builds the menus from the list. An
//! entry without a spot goes to "Sections" or to "Tools".
//!
//! The entries come from `App::window_menu`; [`from_actions`] turns a compact
//! toolbar's actions into entries, [`numbered`] and [`pick`] map them to the
//! app's own keys. An app that publishes nothing answers an empty list, and the
//! bar shows only Full screen and Close.

use resvg::tiny_skia::Color;
use serde_json::{json, Value};

use crate::canvas::{fill_rrect, Canvas};
use crate::color::fade;
use crate::compact::Action;
use crate::geom::{inside, R};
use crate::icons::IconFn;
use crate::{i18n, icon, theme};

/// Side of a control.
pub const BUTTON: f32 = 34.0;
/// Space between the two controls.
pub const GAP: f32 = 4.0;
/// From the window's left edge to the first control ([`left`]: less in a narrow one).
pub const LEFT: f32 = 14.0;
/// Where an app's own header content starts: the controls and a gap after them.
/// A narrow window has more room ([`inset`]).
pub const INSET: f32 = LEFT + 2.0 * BUTTON + GAP + 12.0;
/// Size of the control's glyph.
const GLYPH: f32 = 20.0;
/// A window up to this wide keeps its controls closer to the edge.
pub const NARROW: f32 = 640.0;

/// From the left edge of a window `w` wide to its first control.
pub fn left(w: f32) -> f32 {
    if w <= NARROW { 8.0 } else { LEFT }
}

/// [`INSET`] of a window `w` wide.
pub fn inset(w: f32) -> f32 {
    let n = Control::here().len() as f32;
    left(w) + n * BUTTON + (n - 1.0) * GAP + if w <= NARROW { 6.0 } else { 12.0 }
}

/// A window control.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Control {
    Close,
    Fullscreen,
}

impl Control {
    pub const ALL: [Control; 2] = [Control::Close, Control::Fullscreen];

    /// Those a window has here: on a phone it always fills the screen.
    pub fn here() -> &'static [Control] {
        &Control::ALL[..if crate::written::phone() { 1 } else { 2 }]
    }
}

/// The rectangle of `c` on a header row centered at `cy` (window coordinates), in a
/// window `w` wide.
pub fn rect(c: Control, w: f32, cy: f32) -> R {
    let k = match c {
        Control::Close => 0.0,
        Control::Fullscreen => 1.0,
    };
    (left(w) + k * (BUTTON + GAP), (cy - BUTTON / 2.0).round(), BUTTON, BUTTON)
}

/// Everything the controls cover, to repaint.
pub fn area(w: f32, cy: f32) -> R {
    let r = rect(Control::Close, w, cy);
    (r.0 - 1.0, r.1 - 1.0, 2.0 * BUTTON + GAP + 2.0, BUTTON + 2.0)
}

/// The control at (`x`, `y`).
pub fn hit(w: f32, cy: f32, x: f32, y: f32) -> Option<Control> {
    Control::here().iter().copied().find(|&c| inside(rect(c, w, cy), x, y))
}

/// Paints the controls of a window `w` wide on a header row centered at `cy`: `full` is the window's
/// full-screen state (the button then offers to leave it), `hover` the control
/// under the pointer.
pub fn paint(cv: &mut Canvas, w: f32, cy: f32, full: bool, hover: Option<Control>) {
    let a = area(w, cy);
    crate::slide::fixed(cv, a, false);
    if !cv.visible(a.0, a.1, a.2, a.3) {
        return;
    }
    let t = theme::current();
    let text = t.color("palette.text");
    let radius = t.pill(BUTTON);
    for &c in Control::here() {
        let r = rect(c, w, cy);
        let on = hover == Some(c);
        let (bg, ink): (Option<Color>, Color) = match (c, on) {
            (Control::Close, true) => (Some(t.color("control.button_danger")), t.color("control.button_danger_text")),
            (_, true) => (Some(t.color("palette.soft2")), text),
            (Control::Fullscreen, false) if full => (Some(t.color("control.accent_soft")), t.accent_ink()),
            // Over a picture too: the window's text, not a paler one.
            // Over a player or a photo, black in a light theme too, white.
            _ => (None, cv.ink_over(r, fade(text, 0.85))),
        };
        if let Some(bg) = bg {
            fill_rrect(cv, r.0, r.1, r.2, r.3, radius, bg);
        }
        let name = match c {
            Control::Close => "ui/close",
            Control::Fullscreen if full => "ui/compress",
            Control::Fullscreen => "ui/expand",
        };
        icon::draw(cv, name, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, GLYPH, ink);
    }
}

// ---------- the window menu ----------

/// The word that starts every window-menu message.
pub const MSG: &str = "app-menu";
/// Longest reply: one message datagram (the runtime reads 16 KB).
const MAX_REPLY: usize = 16000;
/// The runtime's message buffer: the longest message an app gets.
pub(crate) const MAX_MESSAGE: usize = 16384;
/// How long after a change the menus are looked at again (a burst counts once).
pub(crate) const SETTLE: std::time::Duration = std::time::Duration::from_millis(200);

/// A menu of the menu bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Title {
    /// Under the window's name: what belongs to the app, such as its settings.
    App,
    File,
    Edit,
    Insert,
    Format,
    View,
    Go,
    /// What plays: play, next, repeat.
    Playback,
    /// A menu of the app's own, with its name in the user's language.
    Own(String),
    Tools,
    /// What an entry without a spot gets: a section of the window.
    Sections,
}

impl Title {
    /// The menus every app shares, in the order they stand in the bar; an app's
    /// own ones come before Tools.
    const SHARED: [(&'static str, Title); 10] = [
        ("@app", Title::App),
        ("@file", Title::File),
        ("@edit", Title::Edit),
        ("@insert", Title::Insert),
        ("@format", Title::Format),
        ("@view", Title::View),
        ("@go", Title::Go),
        ("@playback", Title::Playback),
        ("@sections", Title::Sections),
        ("@tools", Title::Tools),
    ];

    fn rank(&self) -> usize {
        let at = |t: &Title| Title::SHARED.iter().position(|(_, x)| x == t);
        // Between Sections and Tools.
        at(self).map_or(15, |i| if *self == Title::Tools { 20 } else { i })
    }

    /// The word in a message: shared menus are named by the bar, which has their
    /// strings.
    fn word(&self) -> &str {
        match self {
            Title::Own(s) => s,
            t => Title::SHARED.iter().find(|(_, x)| x == t).map_or("", |(w, _)| w),
        }
    }

    fn from_word(w: &str) -> Title {
        Title::SHARED.iter().find(|(x, _)| *x == w).map_or_else(|| Title::Own(w.to_string()), |(_, t)| t.clone())
    }

    /// Its name in the bar ([`load_strings`] first).
    pub fn label(&self) -> String {
        let key = match self {
            Title::Own(s) => return s.clone(),
            Title::App => return String::new(),
            Title::File => "lite.window.menu.file",
            Title::Edit => "lite.window.menu.edit",
            Title::Insert => "lite.window.menu.insert",
            Title::Format => "lite.window.menu.format",
            Title::View => "lite.window.menu.view",
            Title::Go => "lite.window.menu.go",
            Title::Playback => "lite.window.menu.playback",
            Title::Tools => "lite.window.menu.tools",
            Title::Sections => "hud.windowSections",
        };
        i18n::t(key).to_string()
    }
}

/// Where an entry stands in the menu bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    pub menu: Title,
    /// The submenus it is in, from the menu down.
    pub sub: Vec<String>,
    /// The keys that do the same in the window (`Ctrl+N`).
    pub keys: Option<String>,
    /// A line before it.
    pub line: bool,
}

impl Spot {
    pub fn new(menu: Title) -> Spot {
        Spot { menu, sub: Vec::new(), keys: None, line: false }
    }

    /// In a menu of the app's own.
    pub fn own(name: &str) -> Spot {
        Spot::new(Title::Own(name.to_string()))
    }

    /// In the submenu `name` of the menu (or of the submenu before).
    pub fn sub(mut self, name: &str) -> Spot {
        self.sub.push(name.to_string());
        self
    }

    pub fn keys(mut self, keys: &str) -> Spot {
        self.keys = Some(keys.to_string());
        self
    }

    pub fn line(mut self) -> Spot {
        self.line = true;
        self
    }
}

/// One row a window offers to the top bar's window menu.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MenuEntry {
    /// What `App::window_menu_run` gets back.
    pub id: u32,
    pub label: String,
    /// A catalog icon name (`ui/plus`), drawn by the menu.
    pub icon: Option<String>,
    /// A section of the window (a view switch, a tab): listed under "Sections",
    /// the current one checked. Else an action.
    pub section: bool,
    /// Checked: the current section, or an action that is on.
    pub on: bool,
    pub disabled: bool,
    /// Its place in the menu bar.
    pub spot: Option<Spot>,
}

impl MenuEntry {
    /// An action of the window.
    pub fn action(id: u32, label: impl Into<String>, icon: Option<&str>) -> MenuEntry {
        MenuEntry { id, label: label.into(), icon: icon.map(str::to_string), ..MenuEntry::default() }
    }

    /// A section of the window; `on` while it shows.
    pub fn section(id: u32, label: impl Into<String>, icon: Option<&str>, on: bool) -> MenuEntry {
        MenuEntry { id, label: label.into(), icon: icon.map(str::to_string), section: true, on, ..MenuEntry::default() }
    }

    pub fn on(mut self, on: bool) -> MenuEntry {
        self.on = on;
        self
    }

    pub fn disabled(mut self, off: bool) -> MenuEntry {
        self.disabled = off;
        self
    }

    pub fn at(mut self, spot: Spot) -> MenuEntry {
        self.spot = Some(spot);
        self
    }
}

/// Gives each entry of a list its place in the menu bar, by its key.
pub fn arrange<K>(mut list: Vec<(K, MenuEntry)>, spot: impl Fn(&K) -> Spot) -> Vec<(K, MenuEntry)> {
    for (k, e) in &mut list {
        e.spot = Some(spot(k));
    }
    list
}

/// A menu of the bar: its title and its rows. A row's id is `first` and the
/// entry's place in the list.
#[derive(Clone, Debug)]
pub struct BarMenu {
    pub title: Title,
    pub rows: Vec<crate::menu::Entry>,
}

/// The menus made of a window's entries, in the bar's order (the app's own rows,
/// [`Title::App`], first when there are any).
pub fn tree(entries: &[MenuEntry], first: u32) -> Vec<BarMenu> {
    use crate::menu::{Entry, Item};
    let mut out: Vec<BarMenu> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let title = match &e.spot {
            Some(s) => s.menu.clone(),
            None if e.section => Title::Sections,
            None => Title::Tools,
        };
        let at = out.iter().position(|m| m.title == title).unwrap_or_else(|| {
            out.push(BarMenu { title, rows: Vec::new() });
            out.len() - 1
        });
        let mut rows = &mut out[at].rows;
        let line = e.spot.as_ref().is_some_and(|s| s.line);
        let subs = e.spot.as_ref().map_or(&[][..], |s| &s.sub);
        for (depth, name) in subs.iter().enumerate() {
            let k = rows.iter().position(|r| matches!(r, Entry::Submenu(it, _) if it.label == *name)).unwrap_or_else(|| {
                // The line goes where the entry's outermost new part does.
                if line && depth == 0 && !rows.is_empty() {
                    rows.push(Entry::Separator);
                }
                rows.push(Entry::Submenu(Item { label: name.clone(), ..Item::default() }, Vec::new()));
                rows.len() - 1
            });
            let Entry::Submenu(_, inner) = &mut rows[k] else { unreachable!() };
            rows = inner;
        }
        if line && !rows.is_empty() {
            rows.push(Entry::Separator);
        }
        rows.push(Entry::Item(Item {
            id: first + i as u32,
            label: e.label.clone(),
            icon: e.icon.as_deref().map(icon_static),
            checked: e.on,
            disabled: e.disabled,
            keys: e.spot.as_ref().and_then(|s| s.keys.clone()),
            ..Item::default()
        }));
    }
    out.sort_by_key(|m| m.title.rank());
    out
}

/// An icon name a menu can hold (`Item::icon` is `&'static`): the names apps
/// send are few, each kept once.
fn icon_static(name: &str) -> &'static str {
    thread_local! {
        static NAMES: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    NAMES.with(|n| {
        let mut n = n.borrow_mut();
        if let Some(s) = n.iter().find(|s| **s == name) {
            return *s;
        }
        let s: &'static str = Box::leak(name.to_string().into_boxed_str());
        n.push(s);
        s
    })
}

/// The actions of a compact toolbar as menu entries, in bar order (folded ones
/// too), each with its key. Actions without a label are left out.
pub fn from_actions<K: Copy>(acts: &[Action<'_, K>]) -> Vec<(K, MenuEntry)> {
    acts.iter()
        .filter(|a| !a.label.is_empty())
        .map(|a| {
            let icon = if a.glyph.is_empty() { a.icon.and_then(icon_name).map(str::to_string) } else { Some(a.glyph.to_string()) };
            (a.id, MenuEntry { id: 0, label: a.label.to_string(), icon, on: a.active, disabled: a.disabled, ..MenuEntry::default() })
        })
        .collect()
}

/// The tools of a formatting row as entries of the menu `title`, in the row's order. Their
/// names may end with the keys that do the same ("Bold (Ctrl+B)"); a list says what is
/// chosen in it there.
pub fn from_tools<K: Copy>(tools: &[crate::formatbar::Item<'_, K>], title: Title, name: impl Fn(&K) -> &'static str) -> Vec<(K, MenuEntry)> {
    use crate::formatbar::Kind;
    tools
        .iter()
        .map(|t| {
            let full = name(&t.id);
            let (label, keys) = match full.rsplit_once(['(', '（']) {
                Some((a, b)) if b.contains('+') => (a.trim_end(), b.trim_end_matches([')', '）'])),
                _ => (full, ""),
            };
            let (icon, more) = match &t.kind {
                Kind::Tool(f) | Kind::Swatch(f, _) => (icon_name(*f), keys),
                Kind::Select { value, .. } => (None, *value),
            };
            let mut spot = Spot::new(title.clone());
            spot.keys = (!more.is_empty()).then(|| more.to_string());
            debug_assert!(!label.is_empty(), "a tool without a name cannot be found");
            (t.id, MenuEntry::action(0, label, icon).on(t.active).disabled(t.disabled).at(spot))
        })
        .collect()
}

/// The views of a tab strip as menu sections, the shown one checked, each
/// with the key `key(i)` the app's own tab press takes.
pub fn from_tabs<K>(tabs: &[crate::tabs::Tab<'_>], shown: usize, key: impl Fn(usize) -> K) -> Vec<(K, MenuEntry)> {
    tabs.iter().enumerate().map(|(i, t)| (key(i), MenuEntry::section(0, t.label, icon_name(t.icon), i == shown))).collect()
}

/// The rows of an app's own [`ContextMenu`](crate::menu::ContextMenu) (its
/// More menu) as window menu actions with the same ids; submenus open flat,
/// headings and separators drop out.
pub fn from_menu(entries: &[crate::menu::Entry]) -> Vec<MenuEntry> {
    use crate::menu::Entry;
    let mut out = Vec::new();
    for e in entries {
        match e {
            Entry::Item(it) => out.push(MenuEntry::action(it.id, it.label.as_str(), it.icon).on(it.checked).disabled(it.disabled)),
            Entry::Submenu(_, sub) => out.extend(from_menu(sub)),
            Entry::Heading(_) | Entry::Picture(_) | Entry::Separator => {}
        }
    }
    out
}

/// A window's entries numbered by position, for `App::window_menu`: the app
/// builds the same list again in `window_menu_run` and [`pick`]s the key.
pub fn numbered<K>(list: Vec<(K, MenuEntry)>) -> Vec<MenuEntry> {
    list.into_iter().enumerate().map(|(i, (_, e))| MenuEntry { id: i as u32, ..e }).collect()
}

/// The key of entry `id` of a list numbered by [`numbered`].
pub fn pick<K>(list: Vec<(K, MenuEntry)>, id: u32) -> Option<K> {
    list.into_iter().nth(id as usize).map(|(k, _)| k)
}

/// The catalog name of what an icon function draws (`None`: no glyph of the catalog).
pub fn icon_name(f: IconFn) -> Option<&'static str> {
    crate::icons::name_of(f).or_else(|| crate::icon::name_drawn(f).map(|n| icon_static(&n)))
}

/// The entries as the reply's JSON, cut to fit one message. A menu and submenu
/// are named only where they change from the entry before.
pub fn encode(entries: &[MenuEntry]) -> String {
    let mut list: Vec<Value> = Vec::with_capacity(entries.len());
    let mut len = 2;
    let mut place: Option<(&Title, &[String])> = None;
    for e in entries {
        let mut v = json!({ "id": e.id, "label": e.label });
        if let Some(i) = &e.icon {
            v["icon"] = json!(i);
        }
        if e.section {
            v["section"] = json!(true);
        }
        if e.on {
            v["on"] = json!(true);
        }
        if e.disabled {
            v["off"] = json!(true);
        }
        let here = e.spot.as_ref().map(|s| (&s.menu, &s.sub[..]));
        if here != place {
            v["in"] = match here {
                Some((m, sub)) => std::iter::once(m.word()).chain(sub.iter().map(String::as_str)).collect(),
                None => Value::Null,
            };
        }
        if let Some(s) = &e.spot {
            if let Some(k) = &s.keys {
                v["keys"] = json!(k);
            }
            if s.line {
                v["line"] = json!(true);
            }
        }
        let s = v.to_string();
        if len + s.len() + 1 > MAX_REPLY - 200 {
            break;
        }
        len += s.len() + 1;
        place = here;
        list.push(v);
    }
    Value::Array(list).to_string()
}

/// The entries of a reply's JSON (nothing when it does not parse).
pub fn decode(json: &str) -> Vec<MenuEntry> {
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    let mut place: Option<Spot> = None;
    list.iter()
        .filter_map(|v| {
            let flag = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
            match v.get("in") {
                Some(Value::Array(p)) => {
                    let mut p = p.iter().filter_map(Value::as_str);
                    place = p.next().map(|m| Spot { sub: p.map(str::to_string).collect(), ..Spot::new(Title::from_word(m)) });
                }
                Some(_) => place = None,
                None => {}
            }
            Some(MenuEntry {
                id: u32::try_from(v.get("id")?.as_u64()?).ok()?,
                label: v.get("label")?.as_str()?.to_string(),
                icon: v.get("icon").and_then(Value::as_str).map(str::to_string),
                section: flag("section"),
                on: flag("on"),
                disabled: flag("off"),
                spot: place.clone().map(|s| Spot { keys: v.get("keys").and_then(Value::as_str).map(str::to_string), line: flag("line"), ..s }),
            })
        })
        .collect()
}

/// A request a window got on its message socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request<'a> {
    /// Send the menu to the app `reply_to`, once.
    Ask { reply_to: &'a str },
    /// The same, and again whenever it changes.
    Watch { reply_to: &'a str },
    /// Without a name: the bar at the top, which was the only one once.
    Unwatch { who: &'a str },
    /// Run the entry `id`.
    Run(u32),
}

/// Reads a window-menu message (`app-menu ask|watch <app>`, `app-menu unwatch`,
/// `app-menu run <id>`).
pub fn request(msg: &str) -> Option<Request<'_>> {
    let rest = msg.strip_prefix(MSG)?.strip_prefix(' ')?;
    let (verb, arg) = rest.split_once(' ').unwrap_or((rest, ""));
    // Only a plain app name: the reply goes to `<name>.sock` in the runtime folder.
    let plain = !arg.is_empty() && arg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    match verb {
        "ask" if plain => Some(Request::Ask { reply_to: arg }),
        "watch" if plain => Some(Request::Watch { reply_to: arg }),
        "unwatch" if plain || arg.is_empty() => Some(Request::Unwatch { who: if plain { arg } else { "lite-bar" } }),
        "run" => arg.trim().parse().ok().map(Request::Run),
        _ => None,
    }
}

/// The reply to `ask`: `app-menu items <app> <json>`.
pub fn reply(app: &str, entries: &[MenuEntry]) -> String {
    format!("{MSG} items {app} {}", encode(entries))
}

/// Reads a reply: the app it comes from and its entries.
pub fn items(msg: &str) -> Option<(&str, Vec<MenuEntry>)> {
    let rest = msg.strip_prefix(MSG)?.strip_prefix(" items ")?;
    let (app, json) = rest.split_once(' ')?;
    Some((app, decode(json)))
}

// ---------- strings ----------

const EN: &str = include_str!("../i18n/window/en.json");
const CATALOGS: &[(&str, &str)] = &[
    ("bg", include_str!("../i18n/window/bg.json")),
    ("cs", include_str!("../i18n/window/cs.json")),
    ("da", include_str!("../i18n/window/da.json")),
    ("de", include_str!("../i18n/window/de.json")),
    ("el", include_str!("../i18n/window/el.json")),
    ("es", include_str!("../i18n/window/es.json")),
    ("et", include_str!("../i18n/window/et.json")),
    ("fi", include_str!("../i18n/window/fi.json")),
    ("fr", include_str!("../i18n/window/fr.json")),
    ("ga", include_str!("../i18n/window/ga.json")),
    ("hr", include_str!("../i18n/window/hr.json")),
    ("hu", include_str!("../i18n/window/hu.json")),
    ("it", include_str!("../i18n/window/it.json")),
    ("lt", include_str!("../i18n/window/lt.json")),
    ("lv", include_str!("../i18n/window/lv.json")),
    ("mt", include_str!("../i18n/window/mt.json")),
    ("nl", include_str!("../i18n/window/nl.json")),
    ("pl", include_str!("../i18n/window/pl.json")),
    ("pt", include_str!("../i18n/window/pt.json")),
    ("ro", include_str!("../i18n/window/ro.json")),
    ("ru", include_str!("../i18n/window/ru.json")),
    ("sk", include_str!("../i18n/window/sk.json")),
    ("sl", include_str!("../i18n/window/sl.json")),
    ("sv", include_str!("../i18n/window/sv.json")),
    ("uk", include_str!("../i18n/window/uk.json")),
];

/// Loads the window strings (LiteAura's keys: `common.close`, `ctx.fullscreen`,
/// `touchbar.closeWindow`, `hud.windowSections`...) for the shell parts that
/// show window menus (the bar, the dock). Built into the binary, 26 languages.
pub fn load_strings() {
    let lang = i18n::language();
    let active = CATALOGS.iter().find(|(c, _)| *c == lang).map(|(_, s)| *s);
    i18n::load_str(EN, active);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_sit_left_in_order() {
        let c = rect(Control::Close, 900.0, 23.0);
        let f = rect(Control::Fullscreen, 900.0, 23.0);
        assert_eq!(c.0, LEFT);
        assert!(f.0 > c.0 + c.2);
        assert!(f.0 + f.2 < INSET);
        assert_eq!(hit(900.0, 23.0, c.0 + 2.0, 23.0), Some(Control::Close));
        assert_eq!(hit(900.0, 23.0, f.0 + 2.0, 23.0), Some(Control::Fullscreen));
        assert_eq!(hit(900.0, 23.0, INSET + 1.0, 23.0), None);
        assert_eq!(hit(900.0, 23.0, c.0 + 2.0, 60.0), None);
        let a = area(900.0, 23.0);
        assert!(a.0 <= c.0 && a.0 + a.2 >= f.0 + f.2);
    }

    #[test]
    fn menu_round_trip() {
        let entries = vec![
            MenuEntry::section(1, "Notes", Some("ui/doc"), true),
            MenuEntry::section(2, "Archive", None, false),
            MenuEntry::action(10, "New \"note\"", Some("ui/plus")),
            MenuEntry::action(11, "Delete", Some("ui/trash")).disabled(true),
        ];
        let msg = reply("lite-notes", &entries);
        let (app, back) = items(&msg).unwrap();
        assert_eq!(app, "lite-notes");
        assert_eq!(back, entries);
        assert!(items("app-menu items lite-x not json").unwrap().1.is_empty());
    }

    fn arranged() -> Vec<MenuEntry> {
        let list = vec![
            ('t', MenuEntry::action(0, "Translate", None)),
            ('a', MenuEntry::section(0, "Archive", None, true)),
            ('n', MenuEntry::action(0, "New", Some("ui/plus"))),
            ('m', MenuEntry::action(0, "By name", None).on(true)),
            ('d', MenuEntry::action(0, "By date", None)),
            ('x', MenuEntry::action(0, "Delete", None).disabled(true)),
            ('s', MenuEntry::action(0, "Settings", None)),
            ('p', MenuEntry::action(0, "Pin", None)),
        ];
        numbered(arrange(list, |k| match k {
            'a' => Spot::new(Title::Go),
            'n' => Spot::new(Title::File).keys("Ctrl+N"),
            'm' | 'd' => Spot::new(Title::View).sub("Sort by"),
            'x' => Spot::new(Title::File).line(),
            's' => Spot::new(Title::App),
            'p' => Spot::own("Note"),
            _ => Spot::new(Title::Tools),
        }))
    }

    #[test]
    fn spots_travel_with_the_entries() {
        let entries = arranged();
        assert_eq!(items(&reply("lite-notes", &entries)).unwrap().1, entries);
        // One without a spot after one with.
        let mixed = vec![entries[1].clone(), MenuEntry::action(1, "Plain", None), entries[3].clone()];
        assert_eq!(items(&reply("lite-notes", &mixed)).unwrap().1, mixed);
    }

    #[test]
    fn entries_become_the_bars_menus() {
        use crate::menu::Entry;
        let menus = tree(&arranged(), 100);
        let titles: Vec<&Title> = menus.iter().map(|m| &m.title).collect();
        assert_eq!(titles, [&Title::App, &Title::File, &Title::View, &Title::Go, &Title::Own("Note".into()), &Title::Tools]);
        // File: New, a line, Delete; the ids are the places in the list.
        assert!(matches!(&menus[1].rows[..], [Entry::Item(n), Entry::Separator, Entry::Item(x)]
            if n.id == 102 && n.keys.as_deref() == Some("Ctrl+N") && x.id == 105 && x.disabled));
        // View: one submenu with both orders.
        assert!(matches!(&menus[2].rows[..], [Entry::Submenu(s, inner)] if s.label == "Sort by" && inner.len() == 2));
        // What has no spot.
        let plain = tree(&[MenuEntry::section(1, "All", None, true), MenuEntry::action(5, "New", None)], 0);
        assert_eq!(plain.iter().map(|m| m.title.clone()).collect::<Vec<_>>(), [Title::Sections, Title::Tools]);
        assert!(std::ptr::eq(icon_static("ui/plus"), icon_static("ui/plus")));
    }

    #[test]
    fn long_menus_fit_one_message() {
        let entries: Vec<MenuEntry> = (0..500).map(|i| MenuEntry::action(i, "x".repeat(60), Some("ui/plus"))).collect();
        let msg = reply("lite-notes", &entries);
        assert!(msg.len() <= MAX_REPLY);
        assert!(!items(&msg).unwrap().1.is_empty());
    }

    #[test]
    fn requests() {
        assert_eq!(request("app-menu ask lite-bar"), Some(Request::Ask { reply_to: "lite-bar" }));
        assert_eq!(request("app-menu watch lite-bar"), Some(Request::Watch { reply_to: "lite-bar" }));
        assert!(matches!(request("app-menu unwatch"), Some(Request::Unwatch { .. })));
        assert_eq!(request("app-menu watch a/b"), None);
        assert_eq!(request("app-menu run 7"), Some(Request::Run(7)));
        assert_eq!(request("app-menu ask ../etc"), None);
        assert_eq!(request("app-menu ask "), None);
        assert_eq!(request("app-menu run x"), None);
        assert_eq!(request("refresh"), None);
        assert_eq!(request("app-menuask x"), None);
    }

    #[test]
    fn toolbar_actions_become_entries() {
        let acts = [
            Action::icon(1u8, crate::icons::plus, "New").active(true),
            Action::icon(2u8, crate::icons::trash, "Delete").disabled(true),
            Action::icon(3u8, crate::icons::more, ""),
        ];
        let list = from_actions(&acts);
        assert_eq!(list.len(), 2);
        let e = numbered(list.clone());
        assert_eq!(e[0], MenuEntry::action(0, "New", Some("ui/plus")).on(true));
        assert_eq!(e[1], MenuEntry::action(1, "Delete", Some("ui/trash")).disabled(true));
        assert_eq!(pick(list.clone(), 1), Some(2u8));
        assert_eq!(pick(list, 5), None);
    }

    #[test]
    fn tabs_and_more_menus_become_entries() {
        let tabs = [crate::tabs::Tab { label: "Day", icon: crate::icons::plus }, crate::tabs::Tab { label: "Week", icon: crate::icons::trash }];
        let list = from_tabs(&tabs, 1, |i| i * 10);
        assert_eq!(list[0], (0, MenuEntry::section(0, "Day", Some("ui/plus"), false)));
        assert_eq!(list[1], (10, MenuEntry::section(0, "Week", Some("ui/trash"), true)));

        use crate::menu::{Entry, Item};
        let more = vec![
            Entry::Heading("Files".into()),
            Entry::Item(Item::new(7, "New folder", "ui/folder-plus")),
            Entry::Separator,
            Entry::Submenu(Item::new(0, "Filter", "ui/image"), vec![Entry::Item(Item::new(9, "All", "ui/grid").checked(true))]),
        ];
        let rows = from_menu(&more);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], MenuEntry::action(7, "New folder", Some("ui/folder-plus")));
        assert_eq!(rows[1], MenuEntry::action(9, "All", Some("ui/grid")).on(true));
    }
}
