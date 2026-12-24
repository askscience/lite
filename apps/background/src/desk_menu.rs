//! The desktop's right-click menu, LiteAura's `desktopMenu()` (`contextMenu.js`): the
//! same entries in the same order with the same words and icons, and the background's.

use lite_core::sway::{self, Workspace};
use lite_core::{apps, bus};
use lite_ui::app::{Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer};
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::{i18n, theme, Canvas, Text};

const NEW: u32 = 1;
const REMOVE: u32 = 2;
const WIDGETS: u32 = 3;
const EXIT_FULLSCREEN: u32 = 4;
const TILES: u32 = 5;
const WINDOWS: u32 = 6;
const NOTHING: u32 = 7;
const BACKGROUND: u32 = 8;
/// The workspaces of the submenu, in their order.
const SWITCH: u32 = 100;

/// What the menu shows, read from sway as it opens.
#[derive(Default)]
struct Now {
    workspaces: Vec<Workspace>,
    /// A fullscreen window in sight and its name: on another screen, for it covers the
    /// desktop of its own.
    fullscreen: Option<(i64, String)>,
    /// Whether windows are tiled; `None` where the bar has no tiling.
    tiling: Option<bool>,
}

/// Settings, Desktop, Layout: the bar does the tiling.
fn tiling() -> Option<bool> {
    Some(lite_core::Settings::load().tiling)
}

impl Now {
    fn read() -> Now {
        let wins = sway::Ipc::connect_to("[]").map(|mut i| i.windows()).unwrap_or_default();
        let fullscreen = wins.into_iter().find(|w| w.fullscreen && w.visible).map(|w| {
            let name = apps::find(&w.app_id, i18n::language()).map(|a| a.name).unwrap_or(w.title);
            (w.id, name)
        });
        Now { workspaces: sway::workspaces_now(), fullscreen, tiling: tiling() }
    }

    fn entries(&self) -> Vec<Entry> {
        let item = |id, key, icon| Item::new(id, i18n::t(key), icon);
        let plain = |id, label: String, on| Entry::Item(Item { id, label, ..Item::default() }.checked(on));
        let mut v = vec![Entry::Heading(i18n::t("ctx.desktop").into())];
        if let Some((_, name)) = &self.fullscreen {
            v.push(Entry::Item(Item::new(EXIT_FULLSCREEN, i18n::tf("ctx.exitFullscreenFor", &[("name", name)]), "ui/expand")));
            v.push(Entry::Separator);
        }
        v.push(Entry::Item(item(NEW, "ctx.newWorkspace", "ui/plus")));
        v.push(Entry::Item(item(REMOVE, "ctx.removeWorkspace", "ui/minus").disabled(self.workspaces.len() <= 1)));
        v.push(Entry::Separator);
        let label = |w: &Workspace| if w.num >= 0 { i18n::tf("ctx.workspaceNumber", &[("n", &w.num.to_string())]) } else { w.name.clone() };
        let list = self.workspaces.iter().enumerate().map(|(i, w)| plain(SWITCH + i as u32, label(w), w.focused)).collect();
        v.push(Entry::Submenu(item(NOTHING, "ctx.switchToWorkspace", "ui/grid"), list));
        if let Some(tiles) = self.tiling {
            let list = vec![plain(TILES, i18n::t("ctx.layoutTiling").into(), tiles), plain(WINDOWS, i18n::t("ctx.layoutWindows").into(), !tiles)];
            v.push(Entry::Submenu(item(NOTHING, "ctx.layout", "ui/arranger"), list));
        }
        v.push(Entry::Separator);
        v.push(Entry::Item(item(BACKGROUND, "settings.appearance.background.heading", "ui/image")));
        v.push(Entry::Item(item(WIDGETS, "widgets.edit", "ui/grid")));
        v
    }

    fn act(&self, id: u32) {
        match id {
            NEW => bar("workspace new"),
            REMOVE => bar("workspace remove"),
            WIDGETS => bus::send_or_start(bus::WIDGETS, "edit"),
            BACKGROUND => bus::send_or_start(bus::SETTINGS, "background"),
            EXIT_FULLSCREEN => {
                if let Some((win, _)) = &self.fullscreen {
                    sway::run_once(&format!("[con_id={win}] fullscreen disable"));
                }
            }
            TILES => bar("tiling on"),
            WINDOWS => bar("tiling off"),
            i => {
                if let Some(w) = i.checked_sub(SWITCH).and_then(|i| self.workspaces.get(i as usize)) {
                    sway::run_once(&format!("workspace {}", sway::quote(&w.name)));
                }
            }
        }
    }
}

/// `lite-bar` knows how: the same as the keys. The shell ends at once, so nothing is
/// left to wait for.
fn bar(args: &str) {
    let _ = std::process::Command::new("sh").arg("-c").arg(format!("lite-bar {args} >/dev/null 2>&1 &")).status();
}

/// The open menu, on a surface of its own above the windows: it closes with a click
/// anywhere else.
pub struct DeskMenu {
    pub id: Id,
    at: (f32, f32),
    now: Now,
    menu: Option<ContextMenu>,
    /// The letters are loaded with the menu and let go with it: the background keeps none.
    text: Text,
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
        DeskMenu { id, at: (x, y), now: Now::read(), menu: None, text: Text::new() }
    }

    pub fn configured(&mut self, w: u32, h: u32) {
        self.menu = Some(ContextMenu::at(&self.text, self.now.entries(), self.at.0, self.at.1, (w as f32, h as f32)));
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
                    self.now.act(id);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(v: &[Entry]) -> Vec<String> {
        v.iter()
            .map(|e| match e {
                Entry::Heading(s) => format!("# {s}"),
                Entry::Picture(p) => format!("# {}", p.title),
                Entry::Separator => "-".into(),
                Entry::Item(i) => format!("{}{}{}", if i.checked { "*" } else { "" }, i.label, if i.disabled { " (off)" } else { "" }),
                Entry::Submenu(i, l) => format!("{} > {}", i.label, labels(l).join(", ")),
            })
            .collect()
    }

    #[test]
    fn the_entries_are_liteauras() {
        i18n::load(bus::BACKGROUND, include_str!("../i18n/en.json"));
        let ws = |num: i32, focused| Workspace { num, name: num.to_string(), focused, visible: focused, urgent: false, windows: true };
        let mut n = Now { workspaces: vec![ws(1, true)], ..Now::default() };
        assert_eq!(labels(&n.entries()), ["# Desktop", "New workspace", "Remove workspace (off)", "-", "Switch to workspace > *Workspace 1", "-", "Background", "Edit widgets"]);
        n.workspaces = vec![ws(1, false), ws(3, true), Workspace { name: "mail".into(), ..ws(-1, false) }];
        n.fullscreen = Some((7, "Videos".into()));
        n.tiling = Some(true);
        assert_eq!(
            labels(&n.entries()),
            ["# Desktop", "Exit full screen (Videos)", "-", "New workspace", "Remove workspace", "-", "Switch to workspace > Workspace 1, *Workspace 3, mail", "Layout > *Tiling, Windows", "-", "Background", "Edit widgets"]
        );
    }
}
