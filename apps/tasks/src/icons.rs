//! The icons lite-tasks draws: glyphs of the icon library, by the names LiteAura's
//! Tasks plugin uses. The library renders each one once per size and keeps it, so
//! a repaint only copies pixels, whatever the color.

use lite_ui::tiny_skia::Color;
use lite_ui::{icon, Canvas};

use crate::model::LIST_ICONS;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    Calendar,
    Forward,
    Warning,
    Check,
    List,
    Archive,
    Star,
    Repeat,
    Reminder,
    Doc,
    Trash,
    Pencil,
    FolderPlus,
    Search,
    Undo,
    Plus,
    Close,
    Back,
    ChevronRight,
    ChevronDown,
    /// A list's own icon: one of the catalog names of `LIST_ICONS`.
    Named(&'static str),
}

impl Icon {
    /// The icon for a list's catalogue name (`ui/star`), as LiteAura stores it;
    /// a name the app does not offer shows the plain list.
    pub fn from_name(name: &str) -> Icon {
        LIST_ICONS.iter().find(|(n, _)| *n == name).map_or(Icon::List, |(n, _)| Icon::Named(n))
    }

    /// Its name in the icon library.
    pub fn name(self) -> &'static str {
        match self {
            Icon::Calendar => "ui/calendar",
            Icon::Forward => "ui/forward",
            Icon::Warning => "ui/warning",
            Icon::Check => "ui/check",
            Icon::List => "ui/list",
            Icon::Archive => "ui/archive",
            Icon::Star => "ui/star",
            Icon::Repeat => "ui/loop",
            Icon::Reminder => "ui/history",
            Icon::Doc => "ui/doc",
            Icon::Trash => "ui/trash",
            Icon::Pencil => "ui/pencil",
            Icon::FolderPlus => "ui/folder-plus",
            Icon::Search => "ui/search",
            Icon::Undo => "ui/undo",
            Icon::Plus => "ui/plus",
            Icon::Close => "ui/close",
            Icon::Back => "ui/chevron-left",
            Icon::ChevronRight => "ui/chevron-right",
            Icon::ChevronDown => "ui/chevron-down",
            Icon::Named(n) => n,
        }
    }
}

/// Draws `icon` in a square of side `s` centered on (cx, cy).
pub fn draw(cv: &mut Canvas, icon: Icon, cx: f32, cy: f32, s: f32, color: Color) {
    icon::draw(cv, icon.name(), cx, cy, s, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_icons_draw_their_own_name() {
        for (name, _) in LIST_ICONS {
            assert_eq!(Icon::from_name(name).name(), name);
        }
        assert_eq!(Icon::from_name("ui/nothing"), Icon::List);
    }
}
