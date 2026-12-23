//! Desktop widgets: the cell grid, where each placed widget sits, and which
//! widgets the installed apps offer.
//!
//! The rules follow LiteAura's `widgetGrid.js`: sizes are `<columns>x<rows>` in
//! cells, widgets never overlap, a new one goes to the first free spot. The
//! layout lives in `~/.config/lite/widgets.json`:
//!
//! ```json
//! { "items": [{ "id": "w1", "app": "lite-clock", "widget": "alarms", "x": 0, "y": 0, "w": 2, "h": 2, "config": {} }] }
//! ```
//!
//! An app offers widgets with a manifest, `<data dir>/lite/widgets/<app>.json`
//! (LiteAura's `widgets.json` plus `app`): it draws all its placed widgets in one
//! process, `<app> --widgets`, which listens on [`bus_name`] for `reload`.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// Cell side and gap, in pixels (LiteAura's desktop grid).
pub const CELL: i32 = 92;
pub const GAP: i32 = 14;
/// Space between the screen edges (below the bar) and the grid.
pub const MARGIN: i32 = 14;
/// Largest side of a widget, in cells.
pub const MAX_SIDE: i32 = 12;

/// A widget's size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub w: i32,
    pub h: i32,
}

/// `"2x2"` (or `2×2`) into a size, 1 to 12 cells a side.
pub fn parse_size(text: &str) -> Option<Size> {
    let t = text.trim();
    let (a, b) = t.split_once('x').or_else(|| t.split_once('×'))?;
    let (w, h) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    ((1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h)).then_some(Size { w, h })
}

/// One widget an app offers.
#[derive(Clone, Debug)]
pub struct WidgetDef {
    pub id: String,
    pub icon: String,
    /// Allowed sizes, smallest area first; never empty.
    pub sizes: Vec<Size>,
    pub default: Size,
    /// English name and description.
    pub name: String,
    pub description: String,
    /// Translations: language code, name, description (written into the manifest
    /// from the app's catalogs by the port script).
    pub names: Vec<(String, String, String)>,
}

impl WidgetDef {
    fn from_json(v: &Value) -> Option<WidgetDef> {
        let id = v.get("id")?.as_str()?.to_string();
        let mut sizes: Vec<Size> = v
            .get("sizes")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|s| s.as_str().and_then(parse_size)).collect())
            .unwrap_or_default();
        sizes.dedup();
        if sizes.is_empty() {
            sizes.push(Size { w: 2, h: 2 });
        }
        sizes.sort_by_key(|s| (s.w * s.h, s.w));
        sizes.dedup();
        let want = v.get("default").and_then(Value::as_str).and_then(parse_size);
        let default = want.filter(|w| sizes.contains(w)).unwrap_or(sizes[0]);
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let mut names = Vec::new();
        if let Some(map) = v.get("names").and_then(Value::as_object) {
            for (lang, n) in map {
                let d = v.get("descriptions").and_then(|d| d.get(lang)).and_then(Value::as_str).unwrap_or("");
                if let Some(n) = n.as_str() {
                    names.push((lang.clone(), n.to_string(), d.to_string()));
                }
            }
        }
        Some(WidgetDef { id, icon: text("icon"), sizes, default, name: text("name"), description: text("description"), names })
    }

    /// Name and description in language `lang`, English when there is none.
    pub fn text_in(&self, lang: &str) -> (&str, &str) {
        match self.names.iter().find(|(l, ..)| l == lang) {
            Some((_, n, d)) => (n, if d.is_empty() { &self.description } else { d }),
            None => (&self.name, &self.description),
        }
    }

    /// The largest allowed size: the widget's maximum.
    pub fn max_size(&self) -> Size {
        *self.sizes.last().unwrap()
    }

    /// The allowed size nearest to a dragged `w`×`h` (resizing snaps to it).
    pub fn nearest_size(&self, w: i32, h: i32) -> Size {
        let mut best = self.sizes[0];
        let mut score = i32::MAX;
        for s in &self.sizes {
            let d = (s.w - w).abs() + (s.h - h).abs();
            if d <= score {
                score = d;
                best = *s;
            }
        }
        best
    }
}

/// The widgets one app offers.
#[derive(Clone, Debug)]
pub struct Manifest {
    /// The app's binary name, `lite-clock`.
    pub app: String,
    pub widgets: Vec<WidgetDef>,
}

impl Manifest {
    pub fn parse(app: &str, text: &str) -> Option<Manifest> {
        let v: Value = serde_json::from_str(text).ok()?;
        let app = v.get("app").and_then(Value::as_str).unwrap_or(app).to_string();
        let widgets: Vec<WidgetDef> = v.get("widgets")?.as_array()?.iter().filter_map(WidgetDef::from_json).collect();
        (!widgets.is_empty()).then_some(Manifest { app, widgets })
    }

    pub fn widget(&self, id: &str) -> Option<&WidgetDef> {
        self.widgets.iter().find(|w| w.id == id)
    }
}

/// Folders searched for manifests, most important first: the user's data dir,
/// `$XDG_DATA_DIRS`, then the prefix of the running binary.
pub fn manifest_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))) {
        dirs.push(home.join("lite/widgets"));
    }
    let data = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.extend(data.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join("lite/widgets")));
    if let Some(prefix) = std::env::current_exe().ok().and_then(|e| e.parent()?.parent().map(Path::to_path_buf)) {
        dirs.push(prefix.join("share/lite/widgets"));
    }
    if let Some(extra) = std::env::var_os("LITE_WIDGETS_DIR") {
        dirs.insert(0, PathBuf::from(extra));
    }
    dirs.dedup();
    dirs
}

/// Every installed manifest, one per app (the first found wins), by app name.
pub fn manifests() -> Vec<Manifest> {
    let mut out: Vec<Manifest> = Vec::new();
    for dir in manifest_dirs() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
        files.sort();
        for f in files {
            let app = f.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
            if out.iter().any(|m| m.app == app) {
                continue;
            }
            if let Some(m) = std::fs::read_to_string(&f).ok().and_then(|t| Manifest::parse(&app, &t)) {
                out.push(m);
            }
        }
    }
    out.sort_by(|a, b| a.app.cmp(&b.app));
    out
}

/// A placed widget.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub app: String,
    pub widget: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// The widget's own settings (a chosen note, say).
    pub config: Value,
}

impl Item {
    /// Top-left corner and size in pixels, from the grid origin (below the bar).
    pub fn rect(&self) -> (i32, i32, i32, i32) {
        cell_rect(self.x, self.y, self.w, self.h)
    }
}

/// Pixels of a cell rectangle, from the grid origin.
pub fn cell_rect(x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
    (MARGIN + x * (CELL + GAP), MARGIN + y * (CELL + GAP), w * CELL + (w - 1) * GAP, h * CELL + (h - 1) * GAP)
}

/// How many cells fit in `length` pixels (after the margins).
pub fn cells_in(length: i32) -> i32 {
    ((length - 2 * MARGIN + GAP) / (CELL + GAP)).max(1)
}

pub fn overlaps(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// Inside a `cols`×`rows` grid and over no other item (`ignore` is the one moving).
pub fn fits(items: &[Item], cand: (i32, i32, i32, i32), cols: i32, rows: i32, ignore: Option<&str>) -> bool {
    if cand.0 < 0 || cand.1 < 0 || cand.0 + cand.2 > cols || cand.1 + cand.3 > rows {
        return false;
    }
    !items.iter().any(|it| Some(it.id.as_str()) != ignore && overlaps((it.x, it.y, it.w, it.h), cand))
}

/// First free top-left spot for `w`×`h`, row by row.
pub fn first_free(items: &[Item], w: i32, h: i32, cols: i32, rows: i32) -> Option<(i32, i32)> {
    (0..=rows - h).flat_map(|y| (0..=cols - w).map(move |x| (x, y))).find(|&(x, y)| fits(items, (x, y, w, h), cols, rows, None))
}

/// Where each item shows on a grid smaller than the one it was placed on: items
/// keep their spot when it fits, the rest move to the first free one or are left
/// out. The stored layout is not changed.
pub fn arrange(items: &[Item], cols: i32, rows: i32) -> Vec<Item> {
    let mut placed: Vec<Item> = Vec::with_capacity(items.len());
    let mut later = Vec::new();
    for it in items {
        let mut c = it.clone();
        c.w = c.w.min(cols);
        if fits(&placed, (c.x, c.y, c.w, c.h), cols, rows, None) {
            placed.push(c);
        } else {
            later.push(c);
        }
    }
    for mut c in later {
        if let Some((x, y)) = first_free(&placed, c.w, c.h, cols, rows) {
            c.x = x;
            c.y = y;
            placed.push(c);
        }
    }
    placed
}

/// The stored layout.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub items: Vec<Item>,
}

/// `~/.config/lite/widgets.json`.
pub fn layout_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
    base.join("lite/widgets.json")
}

impl Layout {
    /// Reads a layout; anything malformed is dropped.
    pub fn parse(text: &str) -> Layout {
        let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let mut items: Vec<Item> = Vec::new();
        for it in v.get("items").and_then(Value::as_array).into_iter().flatten() {
            let s = |k: &str| it.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
            let n = |k: &str, lo: i32, hi: i32| it.get(k).and_then(Value::as_i64).unwrap_or(lo as i64).clamp(lo as i64, hi as i64) as i32;
            let (Some(id), Some(app), Some(widget)) = (s("id"), s("app"), s("widget")) else { continue };
            if items.iter().any(|i| i.id == id) {
                continue;
            }
            let config = it.get("config").filter(|c| c.is_object()).cloned().unwrap_or_else(|| json!({}));
            items.push(Item { id, app, widget, x: n("x", 0, 200), y: n("y", 0, 200), w: n("w", 1, MAX_SIDE), h: n("h", 1, MAX_SIDE), config });
        }
        Layout { items }
    }

    pub fn load() -> Layout {
        std::fs::read_to_string(layout_path()).map(|t| Layout::parse(&t)).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        let items: Vec<Value> = self
            .items
            .iter()
            .map(|i| json!({ "id": i.id, "app": i.app, "widget": i.widget, "x": i.x, "y": i.y, "w": i.w, "h": i.h, "config": i.config }))
            .collect();
        serde_json::to_string_pretty(&json!({ "items": items })).unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = layout_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::paths::write_atomic(&path, self.to_json().as_bytes())
    }

    /// The items an app draws.
    pub fn of_app<'a>(&'a self, app: &'a str) -> impl Iterator<Item = &'a Item> + 'a {
        self.items.iter().filter(move |i| i.app == app)
    }

    /// A new id, not used by any item.
    pub fn new_id(&self) -> String {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let mut n = t;
        loop {
            let id = format!("w{n:x}");
            if !self.items.iter().any(|i| i.id == id) {
                return id;
            }
            n += 1;
        }
    }
}

/// The bus name an app's widget process listens on: `lite-clock-widgets`.
pub fn bus_name(app: &str) -> String {
    format!("{app}-widgets")
}

/// Tells the widget process of every app with placed widgets to read the layout
/// again, starting the ones not running; the ones with none left are told to quit.
pub fn apply(layout: &Layout, previous: &Layout) {
    let mut apps: Vec<&str> = layout.items.iter().map(|i| i.app.as_str()).collect();
    apps.sort_unstable();
    apps.dedup();
    for app in &apps {
        if !crate::bus::send(&bus_name(app), "reload") {
            let _ = std::process::Command::new("sh")
                .arg("-c")
                .arg(r#"setsid "$0" --widgets >/dev/null 2>&1 &"#)
                .arg(app)
                .status();
        }
    }
    for it in &previous.items {
        if !apps.contains(&it.app.as_str()) {
            crate::bus::send(&bus_name(&it.app), "reload");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, x: i32, y: i32, w: i32, h: i32) -> Item {
        Item { id: id.into(), app: "lite-clock".into(), widget: "alarms".into(), x, y, w, h, config: json!({}) }
    }

    #[test]
    fn sizes_parse_and_snap() {
        assert_eq!(parse_size("2x2"), Some(Size { w: 2, h: 2 }));
        assert_eq!(parse_size("4 × 2"), Some(Size { w: 4, h: 2 }));
        assert_eq!(parse_size("0x2"), None);
        assert_eq!(parse_size("13x1"), None);
        let m = Manifest::parse("lite-clock", r#"{"widgets":[{"id":"alarms","sizes":["4x2","2x1","2x2"],"default":"2x2"}]}"#).unwrap();
        let d = m.widget("alarms").unwrap();
        assert_eq!(d.sizes, [Size { w: 2, h: 1 }, Size { w: 2, h: 2 }, Size { w: 4, h: 2 }]);
        assert_eq!(d.default, Size { w: 2, h: 2 });
        assert_eq!(d.max_size(), Size { w: 4, h: 2 });
        assert_eq!(d.nearest_size(3, 2), Size { w: 4, h: 2 });
        assert_eq!(m.app, "lite-clock");
    }

    #[test]
    fn grid_rules() {
        let items = vec![item("a", 0, 0, 2, 2)];
        assert!(!fits(&items, (1, 1, 2, 2), 8, 4, None));
        assert!(fits(&items, (1, 1, 2, 2), 8, 4, Some("a")));
        assert!(!fits(&items, (7, 0, 2, 1), 8, 4, None));
        assert_eq!(first_free(&items, 2, 2, 8, 4), Some((2, 0)));
        assert_eq!(first_free(&items, 9, 1, 8, 4), None);
        // On a smaller grid the item that no longer fits moves to a free spot.
        let shown = arrange(&[item("a", 0, 0, 2, 2), item("b", 6, 0, 2, 2)], 4, 4);
        assert_eq!((shown[1].x, shown[1].y), (2, 0));
        assert_eq!(cells_in(1024), 9);
        assert_eq!(cell_rect(1, 0, 2, 1), (120, 14, 198, 92));
    }

    #[test]
    fn layout_round_trip_drops_bad_items() {
        let l = Layout::parse(r#"{"items":[{"id":"a","app":"lite-notes","widget":"note","x":1,"y":2,"w":2,"h":2,"config":{"note":"n1"}},{"id":"a","app":"x","widget":"y"},{"app":"x"}]}"#);
        assert_eq!(l.items.len(), 1);
        assert_eq!(l.items[0].config["note"], "n1");
        assert_eq!(Layout::parse(&l.to_json()), l);
        assert!(!l.new_id().is_empty());
    }
}

/// Room around a widget's card for its shadow, in pixels.
pub const FRAME: i32 = 12;

/// The widget surfaces of one app's `--widgets` process: one bottom-layer surface
/// per placed widget, under the windows, kept in step with the layout.
#[derive(Default)]
pub struct Host {
    /// Surface, item.
    pub shown: Vec<(lite_ui::app::Id, Item)>,
}

impl Host {
    /// Reads the layout again and creates, moves or removes this app's surfaces.
    /// Returns the ids of the items that are new or changed size (to repaint);
    /// the host has no item left when `shown` is empty.
    pub fn sync<A: lite_ui::app::App>(&mut self, cx: &mut lite_ui::app::Cx<A>, app: &str) -> Vec<lite_ui::app::Id> {
        use lite_ui::app::{Anchor, KeyboardInteractivity, Layer, LayerSpec};
        let layout = Layout::load();
        let want: Vec<&Item> = layout.of_app(app).collect();
        let mut keep = Vec::with_capacity(want.len());
        let mut fresh = Vec::new();
        for (id, old) in self.shown.drain(..) {
            match want.iter().find(|i| i.id == old.id) {
                Some(new) if (new.x, new.y, new.w, new.h, &new.widget) == (old.x, old.y, old.w, old.h, &old.widget) => {
                    if new.config != old.config {
                        fresh.push(id);
                    }
                    keep.push((id, (*new).clone()));
                }
                _ => cx.destroy(id),
            }
        }
        for it in want {
            if keep.iter().any(|(_, k)| k.id == it.id) {
                continue;
            }
            let (x, y, w, h) = it.rect();
            // Kept: a widget outlives the output it is on.
            let id = cx.create_kept(LayerSpec {
                layer: Layer::Bottom,
                namespace: "lite-widget",
                anchor: Anchor::Top | Anchor::Left,
                size: ((w + 2 * FRAME) as u32, (h + 2 * FRAME) as u32),
                exclusive: 0,
                margin: (y - FRAME, 0, 0, x - FRAME),
                keyboard: KeyboardInteractivity::None,
            });
            fresh.push(id);
            keep.push((id, it.clone()));
        }
        self.shown = keep;
        fresh
    }

    pub fn item(&self, id: lite_ui::app::Id) -> Option<&Item> {
        self.shown.iter().find(|(s, _)| *s == id).map(|(_, i)| i)
    }

    /// The surface of an item.
    pub fn surface(&self, item: &str) -> Option<lite_ui::app::Id> {
        self.shown.iter().find(|(_, i)| i.id == item).map(|(s, _)| *s)
    }
}

/// Paints a widget's card on its surface and returns the card's rectangle (the
/// content goes inside, with its own padding).
pub fn paint_card(cv: &mut lite_ui::Canvas, w: f32, h: f32) -> lite_ui::R {
    let t = lite_ui::theme::current();
    let f = FRAME as f32;
    let r = (f, f, w - 2.0 * f, h - 2.0 * f);
    let radius = t.num("widget.radius");
    lite_ui::widgets::card(cv, r, radius, t.color("widget.background"));
    lite_ui::widget::wash(cv, r, radius, lite_ui::widget::tint());
    r
}

/// The card's rectangle on a surface of `w` x `h`, for a widget that paints a picture
/// in place of the card's own ground ([`paint_shell`]).
pub fn card_rect(w: f32, h: f32) -> lite_ui::R {
    let f = FRAME as f32;
    (f, f, w - 2.0 * f, h - 2.0 * f)
}

/// The card's shadow and edge alone, and its corner radius: the caller fills the
/// inside ([`lite_ui::backdrop`]).
pub fn paint_shell(cv: &mut lite_ui::Canvas, card: lite_ui::R) -> f32 {
    let radius = lite_ui::theme::current().num("widget.radius");
    lite_ui::access::card(cv, card);
    lite_ui::widgets::card_shell(cv, card, radius);
    radius
}

/// Opens an app from a widget, with an optional command (`open <id>`).
pub fn open_app(app: &str, msg: Option<&str>) {
    match msg {
        Some(m) => crate::bus::send_or_start(app, m),
        None => {
            if !crate::bus::send(app, "show") {
                let _ = std::process::Command::new("sh").arg("-c").arg(r#"setsid "$0" >/dev/null 2>&1 &"#).arg(app).status();
            }
        }
    }
}
