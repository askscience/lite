//! The desktop's right-click menu (LiteAura's `contextMenu.js` on the empty desktop):
//! a new workspace, the wallpaper, the widgets, light or dark, Settings.

use lite_core::bus;
use lite_ui::app::{Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer};
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::{i18n, theme, Canvas, Text};

const WORKSPACE: u32 = 1;
const WALLPAPER: u32 = 2;
const WIDGETS: u32 = 3;
const THEME: u32 = 4;
const SETTINGS: u32 = 5;

/// The open menu, on a surface of its own above the windows: it closes with a click
/// anywhere else.
pub struct DeskMenu {
    pub id: Id,
    at: (f32, f32),
    menu: Option<ContextMenu>,
    /// The letters are loaded with the menu and let go with it: the background keeps none.
    text: Text,
}

fn entries() -> Vec<Entry> {
    let item = |id, key, icon| Entry::Item(Item::new(id, i18n::t(key), icon));
    vec![
        item(WORKSPACE, "ctx.newWorkspace", "ui/plus"),
        Entry::Separator,
        item(WALLPAPER, "wearable.wallpaper", "ui/image"),
        item(WIDGETS, "lite.settings.widgets_edit", "ui/pencil"),
        item(THEME, "hud.theme", if is_light() { "ui/moon" } else { "ui/sun" }),
        Entry::Separator,
        item(SETTINGS, "lite.settings.settings", "ui/settings"),
    ]
}

/// Whether the panels are light now.
fn is_light() -> bool {
    let c = theme::current().color("palette.panel");
    0.3 * c.red() + 0.6 * c.green() + 0.1 * c.blue() > 0.5
}

/// Between the light theme and the last dark one, keeping the user's own colours.
fn switch_theme() {
    let t = theme::current();
    let last = theme::config_dir().join("theme-dark");
    let to = if is_light() {
        std::fs::read_to_string(&last).ok().map(|s| s.trim().to_string()).filter(|s| theme::list().iter().any(|t| t.id == *s)).unwrap_or_else(|| "night".into())
    } else {
        let _ = std::fs::write(&last, &t.base);
        "light".into()
    };
    if let Err(e) = theme::write_user(&to, t.user_values()) {
        eprintln!("lite-background: {}: {e}", theme::user_file().display());
    }
}

impl DeskMenu {
    /// Opens at `(x, y)` of the output the pointer is on (the one with the focus).
    pub fn open<A: App>(cx: &mut Cx<A>, x: f32, y: f32) -> DeskMenu {
        // The background itself follows neither the theme nor the language.
        theme::reload();
        i18n::load(bus::BACKGROUND, include_str!("../i18n/en.json"));
        let id = cx.create(LayerSpec {
            layer: Layer::Overlay,
            namespace: "lite-desktop-menu",
            anchor: Anchor::all(),
            size: (0, 0),
            exclusive: -1,
            margin: (0, 0, 0, 0),
            keyboard: KeyboardInteractivity::Exclusive,
        });
        DeskMenu { id, at: (x, y), menu: None, text: Text::new() }
    }

    pub fn configured(&mut self, w: u32, h: u32) {
        self.menu = Some(ContextMenu::at(&self.text, entries(), self.at.0, self.at.1, (w as f32, h as f32)));
    }

    pub fn paint(&mut self, cv: &mut Canvas) {
        lite_ui::glass::set_origin(Some((0.0, 0.0)));
        if let Some(m) = &self.menu {
            m.paint(cv, &mut self.text);
        }
    }

    /// Whether the menu is to close.
    pub fn pointer<A: App>(&mut self, cx: &mut Cx<A>, ev: Pointer) -> bool {
        let Some(m) = self.menu.as_mut() else { return false };
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let before = m.area();
                if m.pointer(&self.text, x, y) {
                    let after = m.area();
                    cx.mark_area(self.id, lite_ui::geom::union(before, after));
                }
            }
            Pointer::Press { x, y, .. } => match m.click(&self.text, x, y) {
                Click::Item(id) => {
                    act(id);
                    return true;
                }
                Click::Inside => {}
                Click::Outside => return true,
            },
            _ => {}
        }
        false
    }
}

fn act(id: u32) {
    match id {
        // `sh` ends at once, so nothing is left to wait for.
        WORKSPACE => {
            let _ = std::process::Command::new("sh").args(["-c", "lite-bar workspace new >/dev/null 2>&1 &"]).status();
        }
        WALLPAPER => bus::send_or_start(bus::SETTINGS, "background"),
        WIDGETS => bus::send_or_start(bus::WIDGETS, "edit"),
        THEME => switch_theme(),
        SETTINGS => bus::send_or_start(bus::SETTINGS, "open"),
        _ => {}
    }
}
