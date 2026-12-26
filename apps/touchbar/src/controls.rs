//! What of a window's menus is worth a key on the bar: what plays first, then its views,
//! then its actions. Apps describe their menus once (docs/messages.md, `app-menu`); nothing
//! is asked of them for the bar.

use lite_ui::chrome::{MenuEntry, Title};

use crate::view::Control;

/// More would only be found by pushing the row around.
const MOST: usize = 12;
/// Of these, views: the places of a file manager would leave no room to its actions.
const VIEWS: usize = 6;

pub fn of(entries: &[MenuEntry]) -> Vec<Control> {
    let title = |e: &MenuEntry| e.spot.as_ref().map(|s| s.menu.clone());
    let rank = |e: &MenuEntry| match title(e) {
        Some(Title::Playback) => Some(0),
        _ if e.section => Some(1),
        Some(Title::App) => None,
        // Undo stays in its place while there is nothing to undo; the rest comes when it can.
        Some(t) if e.disabled && t != Title::Edit => None,
        // Deeper in a menu are lists: sorting, exporting, recent files.
        Some(_) if e.spot.as_ref().is_some_and(|s| !s.sub.is_empty()) => None,
        _ => Some(2),
    };
    let mut found: Vec<(u8, &MenuEntry)> = entries.iter().filter(|e| e.icon.is_some()).filter_map(|e| Some((rank(e)?, e))).collect();
    found.sort_by_key(|f| f.0);
    let main = found.iter().find(|(r, e)| *r == 0 && matches!(e.icon.as_deref(), Some("ui/play" | "ui/pause" | "ui/stop"))).map(|f| f.1.id);
    let mut seen = Vec::new();
    let mut out: Vec<Control> = Vec::new();
    let mut views = 0;
    for (rank, e) in found {
        // Two keys with one picture say nothing without their names.
        if out.len() == MOST || seen.contains(&&e.icon) {
            continue;
        }
        views += usize::from(rank == 1);
        if rank == 1 && views > VIEWS {
            continue;
        }
        seen.push(&e.icon);
        let label = e.label.trim_end_matches('…').to_string();
        out.push(Control { id: e.id, label, icon: e.icon.clone(), on: e.on, disabled: e.disabled, main: main == Some(e.id) });
    }
    if let Some(i) = out.iter().position(|c| c.main) {
        let c = out.remove(i);
        out.insert(0, c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_ui::chrome::Spot;

    #[test]
    fn what_plays_comes_first() {
        let e = |id, icon: &str, t| MenuEntry::action(id, format!("n{id}…"), Some(icon)).at(Spot::new(t));
        let list = [
            e(1, "ui/settings", Title::App),
            e(2, "ui/save", Title::File),
            e(3, "ui/export", Title::File).at(Spot::new(Title::File).sub("Export")),
            e(4, "ui/loop", Title::Playback),
            e(5, "ui/play", Title::Playback),
            MenuEntry::section(6, "List", Some("ui/list"), true),
            MenuEntry::action(7, "No picture", None),
            e(8, "ui/save", Title::Edit),
        ];
        let c = of(&list);
        assert_eq!(c.iter().map(|c| c.id).collect::<Vec<_>>(), [5, 4, 6, 2]);
        assert!(c[0].main && c[2].on && c[3].label == "n2");
    }
}
