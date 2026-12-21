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
//! **Window menu.** The top bar shows the focused window's menu: its sections
//! and actions, then Full screen and Close. A Lite app publishes them through
//! its message socket, built only when asked (nothing runs while idle):
//!
//! ```text
//! bar ──app-menu ask lite-bar──► lite-notes      (lite-ui's runtime answers)
//! lite-notes ──app-menu items lite-notes <json>──► lite-bar
//! bar ──app-menu run 7──► lite-notes             (App::window_menu_run)
//! ```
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

/// Side of a control (LiteAura `.tile-header-btn`: 26 px).
pub const BUTTON: f32 = 26.0;
/// Space between the two controls.
pub const GAP: f32 = 4.0;
/// From the window's left edge to the first control.
pub const LEFT: f32 = 10.0;
/// Where an app's own header content starts: the controls and a gap after them.
pub const INSET: f32 = LEFT + 2.0 * BUTTON + GAP + 8.0;
/// Size of the control's glyph.
const GLYPH: f32 = 15.0;

/// A window control.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Control {
    Close,
    Fullscreen,
}

impl Control {
    pub const ALL: [Control; 2] = [Control::Close, Control::Fullscreen];
}

/// The rectangle of `c` on a header row centered at `cy` (window coordinates).
pub fn rect(c: Control, cy: f32) -> R {
    let k = match c {
        Control::Close => 0.0,
        Control::Fullscreen => 1.0,
    };
    (LEFT + k * (BUTTON + GAP), (cy - BUTTON / 2.0).round(), BUTTON, BUTTON)
}

/// Everything the controls cover, to repaint.
pub fn area(cy: f32) -> R {
    let r = rect(Control::Close, cy);
    (r.0 - 1.0, r.1 - 1.0, 2.0 * BUTTON + GAP + 2.0, BUTTON + 2.0)
}

/// The control at (`x`, `y`).
pub fn hit(cy: f32, x: f32, y: f32) -> Option<Control> {
    Control::ALL.into_iter().find(|&c| inside(rect(c, cy), x, y))
}

/// Paints the controls on a header row centered at `cy`: `full` is the window's
/// full-screen state (the button then offers to leave it), `hover` the control
/// under the pointer.
pub fn paint(cv: &mut Canvas, cy: f32, full: bool, hover: Option<Control>) {
    let a = area(cy);
    if !cv.visible(a.0, a.1, a.2, a.3) {
        return;
    }
    let t = theme::current();
    let (muted, text) = (t.color("palette.muted"), t.color("palette.text"));
    let radius = (t.num("style.control_radius") - 2.0).clamp(0.0, BUTTON / 2.0);
    for c in Control::ALL {
        let r = rect(c, cy);
        let on = hover == Some(c);
        let (bg, ink): (Option<Color>, Color) = match (c, on) {
            (Control::Close, true) => (Some(t.color("control.button_danger")), t.color("palette.danger")),
            (_, true) => (Some(fade(t.color("control.hover"), 0.10)), text),
            (Control::Fullscreen, false) if full => (Some(t.color("control.chip_active")), t.color("palette.accent")),
            _ => (None, muted),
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
/// Longest reply: one message datagram (the runtime reads 8 KB).
const MAX_REPLY: usize = 8000;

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
}

impl MenuEntry {
    /// An action of the window.
    pub fn action(id: u32, label: impl Into<String>, icon: Option<&str>) -> MenuEntry {
        MenuEntry { id, label: label.into(), icon: icon.map(str::to_string), ..MenuEntry::default() }
    }

    /// A section of the window; `on` while it shows.
    pub fn section(id: u32, label: impl Into<String>, icon: Option<&str>, on: bool) -> MenuEntry {
        MenuEntry { id, label: label.into(), icon: icon.map(str::to_string), section: true, on, disabled: false }
    }

    pub fn on(mut self, on: bool) -> MenuEntry {
        self.on = on;
        self
    }

    pub fn disabled(mut self, off: bool) -> MenuEntry {
        self.disabled = off;
        self
    }
}

/// The actions of a compact toolbar as menu entries, in bar order (folded ones
/// too), each with its key. Actions without a label are left out.
pub fn from_actions<K: Copy>(acts: &[Action<'_, K>]) -> Vec<(K, MenuEntry)> {
    acts.iter()
        .filter(|a| !a.label.is_empty())
        .map(|a| {
            let icon = a.icon.and_then(crate::icons::name_of).map(str::to_string);
            (a.id, MenuEntry { id: 0, label: a.label.to_string(), icon, section: false, on: a.active, disabled: a.disabled })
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
            Entry::Heading(_) | Entry::Separator => {}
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

/// The catalog name of an icon function from [`crate::icons`] (`None` for an
/// app's own drawing).
pub fn icon_name(f: IconFn) -> Option<&'static str> {
    crate::icons::name_of(f)
}

/// The entries as the reply's JSON, cut to fit one message.
pub fn encode(entries: &[MenuEntry]) -> String {
    let mut list: Vec<Value> = Vec::with_capacity(entries.len());
    let mut len = 2;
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
        let s = v.to_string();
        if len + s.len() + 1 > MAX_REPLY - 200 {
            break;
        }
        len += s.len() + 1;
        list.push(v);
    }
    Value::Array(list).to_string()
}

/// The entries of a reply's JSON (nothing when it does not parse).
pub fn decode(json: &str) -> Vec<MenuEntry> {
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    list.iter()
        .filter_map(|v| {
            let flag = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
            Some(MenuEntry {
                id: u32::try_from(v.get("id")?.as_u64()?).ok()?,
                label: v.get("label")?.as_str()?.to_string(),
                icon: v.get("icon").and_then(Value::as_str).map(str::to_string),
                section: flag("section"),
                on: flag("on"),
                disabled: flag("off"),
            })
        })
        .collect()
}

/// A request a window got on its message socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request<'a> {
    /// Send the menu to the app `reply_to`.
    Ask { reply_to: &'a str },
    /// Run the entry `id`.
    Run(u32),
}

/// Reads a window-menu message (`app-menu ask <app>`, `app-menu run <id>`).
pub fn request(msg: &str) -> Option<Request<'_>> {
    let rest = msg.strip_prefix(MSG)?.strip_prefix(' ')?;
    let (verb, arg) = rest.split_once(' ')?;
    match verb {
        // Only a plain app name: the reply goes to `<name>.sock` in the runtime folder.
        "ask" if !arg.is_empty() && arg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') => Some(Request::Ask { reply_to: arg }),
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
        let c = rect(Control::Close, 23.0);
        let f = rect(Control::Fullscreen, 23.0);
        assert_eq!(c.0, LEFT);
        assert!(f.0 > c.0 + c.2);
        assert!(f.0 + f.2 < INSET);
        assert_eq!(hit(23.0, c.0 + 2.0, 23.0), Some(Control::Close));
        assert_eq!(hit(23.0, f.0 + 2.0, 23.0), Some(Control::Fullscreen));
        assert_eq!(hit(23.0, INSET + 1.0, 23.0), None);
        assert_eq!(hit(23.0, c.0 + 2.0, 60.0), None);
        let a = area(23.0);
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
