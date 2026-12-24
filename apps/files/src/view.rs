//! Layout and painting of the Files window. Painting reads the layout made
//! in `layout` and `Files::layout_content` and draws only what is in view:
//! the list paints the rows of the scrolled range, the gallery the cells its
//! layout finds there (a binary search), and the thumbnails missing from
//! that range are asked for once.

use lite_ui::button::tool_button;
use lite_ui::canvas::{blend_pixmap_px, clipped, fill_rect, fill_ring, fill_rrect, shadow};
use lite_ui::compact::Action;
use lite_ui::data::{nav_icon, nav_row, row_ground, NAV_ICON, NAV_ICON_X};
use lite_ui::feedback::{self, Tone};
use lite_ui::field;
use lite_ui::icons::{self, IconFn};
use lite_ui::media::{self, Shape};
use lite_ui::overlay::Modal;
use lite_ui::panes::{self, Frame};
use lite_ui::parts::{self, ColumnHead};
use lite_ui::text::baseline as line_at;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::top::{self, Fill, Mini};
use lite_ui::{color, icon, rgba, theme, Canvas, Text, Weight, R};

use crate::gallery::{self, Kind};
use crate::model::{self, Class, ClipOp, Entry, SortKey, TypeFilter, RECENT};
use crate::thumbs::{Req, Source, Thumbs};
use crate::{look, t, DHit, Dialog, Drag, Files, Hit, Pane, PlaceKind, ViewMode, COLHEAD, CRUMBS, HEADER, ROW, SIDE_OPEN, SIDE_RAIL};

/// From the top of the folder's body to its first row of cells.
pub const BODY_TOP: f32 = parts::SIDE_TOP - HEADER;
/// The corners of a cell of the grid, and of the box in it.
const CELL_R: f32 = 14.0;
const BOX_R: f32 = 12.0;
/// The glyph of a folder and of a file in its box.
const FOLDER_GLYPH: f32 = 28.0;
const FILE_GLYPH: f32 = 20.0;
/// The tile with the disk's free space.
const DISK_H: f32 = 87.0;
/// The line with what is selected.
const STATUS: f32 = 30.0;

macro_rules! glyphs {
    ($($f:ident => $name:literal,)*) => {
        $(pub fn $f(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
            icon::draw(cv, $name, cx, cy, s, c);
        })*
    };
}

glyphs! {
    ic_eject => "ui/eject",
}

/// Well-known folders wear their own folder glyph (one per icon set).
pub fn folder_icon(name: &str) -> &'static str {
    match name.to_lowercase().as_str() {
        "desktop" => "ui/folder-desktop",
        "documents" => "ui/folder-documents",
        "downloads" => "ui/folder-downloads",
        "music" => "ui/folder-music",
        "pictures" => "ui/folder-pictures",
        "public" => "ui/folder-public",
        "templates" => "ui/folder-templates",
        "videos" => "ui/folder-videos",
        _ => "ui/folder",
    }
}

/// The places name theirs by content (LiteAura's `CONTENT_GLYPHS`), in the ink of the
/// column whatever the icon set.
pub fn place_icon(name: &'static str) -> &'static str {
    match name {
        "ui/folder-desktop" => "ui/monitor",
        "ui/folder-documents" => "ui/doc",
        "ui/folder-downloads" => "ui/download",
        "ui/folder-music" => "ui/music",
        "ui/folder-pictures" => "ui/image",
        "ui/folder-public" => "ui/users",
        "ui/folder-templates" => "ui/file",
        "ui/folder-videos" => "ui/video",
        _ => name,
    }
}

/// LiteAura's `entryIcon`.
pub fn entry_icon(e: &Entry) -> &'static str {
    if e.dir {
        return folder_icon(&e.name);
    }
    if e.link {
        return "ui/forward";
    }
    match e.class {
        Class::Image => "ui/image",
        Class::Pdf | Class::Office | Class::Text => "ui/doc",
        Class::Video => "ui/video",
        Class::Audio => "ui/music",
        Class::Archive => "ui/archive",
        _ => "ui/file",
    }
}

/// Whether a damage `clip` needs no layer to keep a pane's drawing in `pane`:
/// rows and cells never reach past the pane's sides, so only its top and
/// bottom count (lite-ui widens a wide damage to full rows).
fn within(pane: R, clip: R) -> bool {
    clip.1 >= pane.1 && clip.1 + clip.3 <= pane.1 + pane.3
}

/// Draws `name`, or the plain folder or file when the set lacks it.
pub fn draw_icon(cv: &mut Canvas, name: &str, cx: f32, cy: f32, s: f32, c: Color) {
    if !icon::draw_own(cv, name, cx, cy, s, c) {
        let fallback = if name.starts_with("ui/folder") { "ui/folder" } else { "ui/file" };
        icon::draw_own(cv, fallback, cx, cy, s, c);
    }
}

pub fn baseline(r: R, size: f32) -> f32 {
    (r.1 + r.3 / 2.0 + size * 0.36).round()
}

/// The blue of folders, the same on every ground.
fn folder_blue() -> Color {
    rgba(0x52, 0x94, 0xe2, 1.0)
}

impl Files {
    /// Whether the search is open: a field in the top.
    pub fn view_searching(&self) -> bool {
        self.search.focused || !self.search.is_empty()
    }
}

/// The rows of the list, from their left edge to the right one (the hover of a row
/// reaches a little past the page's padding).
pub fn row_span(f: &Files) -> (f32, f32) {
    let (b, pad) = (f.lay.body, f.lay.pad - parts::ROW_PAD);
    (b.0 + pad, b.0 + b.2 - pad)
}

/// What the window puts in its top.
fn fill(f: &Files) -> Fill<'static, Hit> {
    let stacked = f.panes.is_stacked();
    let places = stacked && f.panes.top() == Pane::Places;
    let mut actions = Vec::with_capacity(3);
    if f.select_mode {
        actions.push(Action::named(Hit::Done, "ui/check", t("plugin.files.toolbar.done")).active(true));
    }
    if !places {
        let icon = if f.view == ViewMode::Grid { "ui/grid" } else { "ui/list" };
        actions.push(Action::named(Hit::ViewToggle, icon, t("plugin.files.toolbar.toggleView")));
    }
    // More is always there, with a menu of the window's own (`Files::app_entries`).
    actions.push(Action::named(Hit::More, "ui/more", t("plugin.files.toolbar.menu")).in_menu());
    let back = if stacked { (!places).then_some(Hit::PaneBack) } else { (!f.history.back.is_empty()).then_some(Hit::Back) };
    Fill {
        back: back.map(|h| (h, t("plugin.files.toolbar.back"))),
        search: Some((Hit::Search, t("plugin.files.toolbar.search"))),
        searching: f.view_searching(),
        actions,
        ..Fill::default()
    }
}

/// The narrowest window with room for the preview at the side.
const PANEL_MIN: f32 = 760.0;

// ---------- layout ----------

pub fn layout(f: &mut Files) {
    let (w, h) = (f.w, f.h);
    let stacked = f.panes.is_stacked();
    let mut l = crate::Lay { stacked, pad: parts::page_pad(w), panel_fits: w >= PANEL_MIN, ..Default::default() };
    let filled = fill(f);
    f.top.layout(&f.text, w, &filled);
    let drive = model::volume_id(&f.cwd).and_then(|id| f.volumes.iter().find(|v| v.id == id)).map(|v| v.label.clone());
    l.crumb_items = model::crumbs(&f.cwd, f.home_label(), t("plugin.files.place.trash"), t("plugin.files.place.recent"), drive.as_deref());
    // Panes.
    let mut y = HEADER;
    if stacked {
        l.side = (0.0, y, w, h - y);
        l.side_view = l.side;
        l.main = l.side;
    } else {
        let sw = if f.places_open { SIDE_OPEN } else { SIDE_RAIL };
        l.side = (0.0, 0.0, sw, h);
        l.side_view = (0.0, y, sw, h - y);
        let pw = if f.panel && l.panel_fits { (w * 0.3).clamp(260.0, 420.0).round() } else { 0.0 };
        l.main = (sw, y, w - sw - pw, h - y);
        if pw > 0.0 {
            l.panel = (w - pw, y, pw, h - y);
        }
    }
    let m = l.main;
    // The path, where the places do not say it: in a folder that is none of them, and
    // over any but the home while they are out of sight.
    let is_place = f.places.iter().any(|p| p.kind != PlaceKind::Sep && p.path == f.cwd);
    if !f.searching && if stacked { !f.cwd.is_empty() } else { !is_place } {
        let (from, to) = (m.0 + l.pad - 8.0, m.0 + m.2 - l.pad);
        layout_crumbs(f, &mut l, from, to, y + 5.0);
        y += CRUMBS;
    }
    if f.view == ViewMode::List {
        l.cols = (m.0, y + 4.0, m.2, COLHEAD);
        y += 4.0 + COLHEAD;
    }
    l.body = (m.0, y, m.2, (h - y).max(0.0));
    let right = m.0 + m.2 - l.pad;
    l.status = (m.0 + l.pad, h - 16.0 - STATUS, (m.2 - 2.0 * l.pad).min(420.0), STATUS);
    l.show_when = m.2 - 2.0 * l.pad >= 480.0;
    l.col_when = if l.show_when { right - 150.0 } else { right };
    l.col_size = if l.show_when { l.col_when - 24.0 } else { right };
    // Places.
    let open = stacked || f.places_open;
    let s = l.side_view;
    let mut y = parts::SIDE_TOP;
    let pad = if open { parts::SIDE_PAD } else { 8.0 };
    for p in &f.places {
        let h = if p.kind == PlaceKind::Sep { 14.0 } else { parts::ROW_ONE };
        l.places.push((s.0 + pad, y, s.2 - 2.0 * pad, h));
        y += h;
    }
    if open && f.space.is_some() {
        l.disk = (s.0 + 16.0, y + 16.0, s.2 - 32.0, DISK_H);
        y += 16.0 + DISK_H;
    }
    f.side_scroll.layout(y - s.1 + 16.0, s.3);
    f.lay = l;
}

fn layout_crumbs(f: &Files, l: &mut crate::Lay, x0: f32, x1: f32, y: f32) {
    let items = &l.crumb_items;
    let n = items.len();
    let widths: Vec<f32> = items.iter().enumerate().map(|(i, (s, _))| f.text.width(s, CRUMB, if i + 1 == n { Weight::Bold } else { Weight::Regular }) + 16.0).collect();
    const SEP: f32 = 14.0;
    const CHEV: f32 = 22.0;
    let total: f32 = widths.iter().sum::<f32>() + SEP * n.saturating_sub(1) as f32 + CHEV;
    let room = (x1 - x0).max(0.0);
    let mut first = 0;
    let mut ellipsis = false;
    if total > room && n > 1 {
        // "… / parent / current": drop crumbs from the left until it fits.
        let ell = f.text.width("…", CRUMB, Weight::Regular) + 16.0 + SEP;
        let mut used = total + ell;
        while first < n - 1 && used > room {
            used -= widths[first] + SEP;
            first += 1;
        }
        ellipsis = first > 0;
    }
    let mut x = x0;
    if ellipsis {
        let ew = f.text.width("…", CRUMB, Weight::Regular) + 16.0;
        l.path_menu = (x, y, ew, 30.0);
        x += ew + SEP;
    }
    for (i, &wi) in widths.iter().enumerate().take(n).skip(first) {
        let w = if i + 1 == n { wi.min((x1 - x - CHEV).max(30.0)) } else { wi };
        l.crumbs.push(((x, y, w, 30.0), i));
        x += w + if i + 1 < n { SEP } else { 0.0 };
    }
    if !ellipsis && f.cwd != RECENT {
        l.path_menu = (x, y, CHEV, 30.0);
    }
}

/// Size of the path's words.
const CRUMB: f32 = 14.0;

// ---------- painting ----------

pub fn paint(f: &mut Files, cv: &mut Canvas) {
    if f.w < 1.0 {
        return;
    }
    let th = theme::current();
    let bg = th.color("palette.panel");
    lite_ui::glass::fill_window(cv, bg);
    // The last paint's list stays in `prev_hits` for the panes this one skips.
    let mut hits = std::mem::take(&mut f.prev_hits);
    hits.clear();
    std::mem::swap(&mut f.prev_hits, &mut f.hits);
    // Under the quick look nothing shows: its rows and pictures are not painted.
    let over = f.preview.frame.filter(|x| x.over && bg.is_opaque() && matches!(f.dialogs.last(), Some(Dialog::Look(_))));
    // Inside the card's rounded corners.
    let inset = 0.3 * th.num("style.radius") + 1.0;
    cv.cover(over.map(|x| (x.card.0 + inset, x.card.1 + inset, x.card.2 - 2.0 * inset, x.card.3 - 2.0 * inset)));
    let mut want = Vec::new();
    if f.lay.stacked {
        let area = f.lay.main;
        match f.panes.frame(f.w) {
            Frame::Still(p) => paint_pane(f, cv, &mut hits, &mut want, p),
            Frame::Slide { under, over, dx } => {
                paint_pane(f, cv, &mut hits, &mut want, under);
                panes::edge(cv, area, dx);
                cv.shifted(dx, 0.0, |cv| {
                    fill_rect(cv, area.0, area.1, area.2, area.3, bg);
                    paint_pane(f, cv, &mut Vec::new(), &mut Vec::new(), over);
                });
            }
        }
    } else {
        paint_pane(f, cv, &mut hits, &mut want, Pane::Places);
        paint_pane(f, cv, &mut hits, &mut want, Pane::Folder);
        paint_panel(f, cv, &mut hits);
    }
    paint_top(f, cv, &mut hits);
    cv.cover(None);
    f.modal_from = hits.len();
    paint_drag(f, cv);
    paint_menu(f, cv, &mut hits);
    paint_dialogs(f, cv, &mut hits);
    f.toast.paint(cv, &mut f.text);
    f.hits = hits;
    ask_thumbs(f, want);
}

/// The preview at the side: of the one file selected, or a word on the folder.
fn paint_panel(f: &mut Files, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let p = f.lay.panel;
    if p.2 <= 0.0 || !f.preview.frame.is_some_and(|x| !x.over) {
        return;
    }
    if !cv.visible(p.0, p.1, p.2, p.3) {
        return lite_ui::geom::keep_hits(hits, &f.prev_hits, p);
    }
    let (count, size) = if f.preview.file.is_none() { status_text(f) } else { Default::default() };
    let place = file_place(f);
    look::paint::paint(&mut f.preview, cv, &mut f.text, f.thumbs.as_mut(), &f.fx, place.as_deref(), (&count, &size), hits, true);
}

/// The folder of the previewed file, where the list mixes folders.
fn file_place(f: &Files) -> Option<String> {
    let e = f.preview.file.as_ref().filter(|_| f.searching || f.cwd == RECENT)?;
    let p = model::parent_of(&e.rel);
    Some(if p.is_empty() { f.home_label().to_string() } else { p })
}

/// Asks for the thumbnails missing from the view (once per new set).
fn ask_thumbs(f: &mut Files, want: Vec<Req>) {
    let Some(th) = &mut f.thumbs else { return };
    let mut h = lite_ui::icon::Stable::new();
    for r in &want {
        h = h.bytes(r.rel.as_bytes()).num(r.w as u64).num(r.h as u64);
    }
    let key = h.finish();
    if key != f.wanted {
        f.wanted = key;
        th.want(want);
    }
}

fn paint_pane(f: &mut Files, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Req>, p: Pane) {
    match p {
        Pane::Places => paint_places(f, cv, hits),
        Pane::Folder => paint_folder(f, cv, hits, want),
    }
}

/// Whether the folder is scrolled so far that the top names it.
pub fn barred(f: &Files) -> bool {
    f.folder_live() && top::scrolled(f.scroll.offset())
}

fn paint_top(f: &mut Files, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let filled = fill(f);
    hits.extend(f.top.hits().map(|(r, h)| (r, h.unwrap_or(Hit::More))));
    let title = if f.searching { t("plugin.files.toolbar.search") } else { f.lay.crumb_items.last().map_or("", |c| c.0.as_str()) };
    let barred = barred(f);
    let fx = &f.fx;
    f.top.paint(cv, &mut f.text, &filled, Some(Mini { picture: None, title }), barred, |h| fx.get(h), fx.get(Hit::More));
    if let Some(r) = f.top.field {
        hits.push((r, Hit::Search));
        let parts = field::search_bar(cv, &mut f.text, r, &f.search, t("plugin.files.search.placeholder"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
        if let Some(c) = parts.clear {
            hits.push((c, Hit::SearchClear));
        }
    }
}

/// The path of a folder that is no place.
fn paint_crumbs(f: &mut Files, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let l = &f.lay;
    let Some(&(first, _)) = l.crumbs.first() else { return };
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let fx = &f.fx;
    let n = l.crumb_items.len();
    for &(r, i) in &l.crumbs {
        let current = i + 1 == n;
        let h = if current { Hit::PathMenu } else { Hit::Crumb(i as u16) };
        if !(current && f.cwd == RECENT) {
            hits.push((r, h));
        }
        let hover = fx.get(h);
        lite_ui::data::row_hover(cv, r, hover);
        let (wgt, ink) = if current { (Weight::Bold, fg) } else { (Weight::Regular, color::mix(muted, fg, hover)) };
        f.text.draw_fit(cv, &l.crumb_items[i].0, r.0 + 8.0, line_at(r.1, r.3, CRUMB), CRUMB, wgt, ink, r.2 - 16.0);
        if !current {
            f.text.draw(cv, "/", r.0 + r.2 + 3.0, line_at(r.1, r.3, CRUMB), CRUMB, Weight::Regular, muted);
        }
    }
    let pm = l.path_menu;
    if pm.2 > 0.0 {
        hits.push((pm, Hit::PathMenu));
        if pm.0 < first.0 {
            lite_ui::data::row_hover(cv, pm, fx.get(Hit::PathMenu));
            f.text.draw(cv, "…", pm.0 + 8.0, line_at(pm.1, pm.3, CRUMB), CRUMB, Weight::Regular, muted);
            f.text.draw(cv, "/", pm.0 + pm.2 + 3.0, line_at(pm.1, pm.3, CRUMB), CRUMB, Weight::Regular, muted);
        } else {
            icons::chevron_down(cv, pm.0 + pm.2 / 2.0, pm.1 + pm.3 / 2.0, 14.0, muted);
        }
    }
}

fn place_active(f: &Files, path: &str) -> bool {
    if f.searching {
        return false;
    }
    if path.is_empty() {
        f.cwd.is_empty()
    } else {
        f.cwd == path || f.cwd.starts_with(&format!("{path}/"))
    }
}

fn paint_places(f: &mut Files, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let th = theme::current();
    let s = f.lay.side;
    if !f.lay.stacked {
        parts::side_ground(cv, s);
    }
    if !cv.visible(f.lay.side_view.0, f.lay.side_view.1, f.lay.side_view.2, f.lay.side_view.3) {
        return lite_ui::geom::keep_hits(hits, &f.prev_hits, s);
    }
    f.side_scroll.pane(cv, f.lay.side_view);
    let open = f.lay.stacked || f.places_open;
    let off = f.side_scroll.offset();
    let view = f.lay.side_view;
    let (muted, faint) = (th.color("palette.muted"), th.color("palette.faint"));
    let drop = match &f.drag {
        Drag::Move { target, .. } => target.clone(),
        _ => None,
    };
    let direct = within(view, cv.clip());
    let mut draw = |cv: &mut Canvas| {
        for (i, p) in f.places.iter().enumerate() {
            let r0 = f.lay.places[i];
            let r = (r0.0, r0.1 - off, r0.2, r0.3);
            if r.1 + r.3 < view.1 || r.1 > view.1 + view.3 {
                continue;
            }
            if p.kind == PlaceKind::Sep {
                continue;
            }
            hits.push((r, Hit::Place(i as u16)));
            let active = place_active(f, &p.path);
            let hover = f.fx.get(Hit::Place(i as u16));
            let missing = match p.kind {
                PlaceKind::Bookmark => f.bookmarks.iter().any(|(b, _, e)| *b == p.path && !e),
                PlaceKind::Volume(v) => f.volumes.get(v).is_some_and(|v| !v.mounted),
                _ => false,
            };
            let trail = matches!(p.kind, PlaceKind::Bookmark) || matches!(p.kind, PlaceKind::Volume(v) if f.volumes.get(v).is_some_and(|v| v.mounted || v.can_eject));
            if open {
                let room = r.2 - 46.0 - if trail { 28.0 } else { 0.0 };
                let label = f.text.fit(&p.label, lite_ui::data::NAV_TEXT, Weight::Medium, room);
                let fg = nav_row(cv, &mut f.text, r, &label, "", Tone::Neutral, active, hover);
                let fg = if missing { faint } else { fg };
                icon::draw(cv, p.icon, r.0 + NAV_ICON_X, r.1 + r.3 / 2.0, NAV_ICON, fg);
                if trail && (hover > 0.0 || active || matches!(p.kind, PlaceKind::Volume(_))) {
                    let b = (r.0 + r.2 - 30.0, r.1 + (r.3 - 26.0) / 2.0, 26.0, 26.0);
                    let (h, ic): (Hit, IconFn) = match p.kind {
                        PlaceKind::Volume(v) => (Hit::Eject(v as u16), ic_eject),
                        _ => (Hit::Unpin(i as u16), icons::close),
                    };
                    hits.push((b, h));
                    tool_button(cv, b.0 + 13.0, b.1 + 13.0, 26.0, ic, muted, f.fx.get(h));
                }
            } else {
                let c = nav_icon(cv, r, active, hover);
                icon::draw(cv, p.icon, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, NAV_ICON, if missing && !active { faint } else { c });
            }
            if drop.as_deref() == Some(p.path.as_str()) && p.path != RECENT {
                drop_ring(cv, r, lite_ui::data::row_radius());
            }
        }
        if let (Some((free, total)), true) = (f.space, f.lay.disk.2 > 0.0) {
            let r = f.lay.disk;
            let r = (r.0, r.1 - off, r.2, r.3);
            if r.1 < view.1 + view.3 && cv.visible(r.0, r.1, r.2, r.3) {
                let size = |k, n| lite_ui::i18n::tf(k, &[("size", &model::format_size(n))]);
                parts::tile(cv, r);
                let room = r.2 - 2.0 * parts::TILE_X;
                let words = (r.0, r.1 + parts::TILE_Y, r.2, 40.6);
                parts::row_text(cv, &mut f.text, words, r.0 + parts::TILE_X, room, &size("plugin.files.widget.free", free), &size("plugin.files.widget.ofTotal", total), false);
                feedback::progress(cv, (r.0 + parts::TILE_X, r.1 + 67.0, room, 4.0), 1.0 - free as f32 / total as f32, false);
            }
        }
    };
    if direct {
        draw(cv);
    } else {
        clipped(cv, view, draw);
    }
    f.side_scroll.paint_bar(cv, view);
}

fn drop_ring(cv: &mut Canvas, r: R, radius: f32) {
    let a = theme::current().color("palette.accent");
    fill_ring(cv, (r.0, r.1, r.2, r.3, radius), (r.0 + 2.0, r.1 + 2.0, r.2 - 4.0, r.3 - 4.0, (radius - 2.0).max(0.0)), a);
}

fn paint_folder(f: &mut Files, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Req>) {
    let m = f.lay.main;
    if !cv.visible(m.0, m.1, m.2, m.3) {
        return lite_ui::geom::keep_hits(hits, &f.prev_hits, m);
    }
    let th = theme::current();
    let body = f.lay.body;
    hits.push((body, Hit::Content));
    f.scroll.pane(cv, body);
    paint_crumbs(f, cv, hits);
    if f.view == ViewMode::List {
        paint_cols(f, cv, hits);
    }
    if f.order.is_empty() {
        if f.loaded || f.searching {
            paint_empty(f, cv, body);
        }
    } else {
        // A damage inside the body's height (a scroll frame, a hover) is clip
        // enough; a taller repaint goes through a layer cut to the body.
        let direct = within(body, cv.clip());
        let mut draw = |cv: &mut Canvas| match f.view {
            ViewMode::List => paint_list(f, cv),
            ViewMode::Grid => paint_grid(f, cv, want),
        };
        if direct {
            draw(cv);
        } else {
            clipped(cv, body, draw);
        }
    }
    if let Drag::Band { x0, y0, x1, y1, .. } = f.drag {
        let off = f.scroll.offset();
        let (ax, ay) = (x0.min(x1), y0.min(y1) - off + body.1);
        let r = (ax, ay, (x1 - x0).abs(), (y1 - y0).abs());
        clipped(cv, body, |cv| {
            let a = th.color("palette.accent");
            fill_rect(cv, r.0, r.1, r.2, r.3, Color::from_rgba(a.red(), a.green(), a.blue(), 0.14).unwrap_or(a));
            fill_ring(cv, (r.0, r.1, r.2, r.3, 0.0), (r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, 0.0), a);
        });
    }
    f.scroll.paint_bar(cv, body);
    paint_status(f, cv);
}

fn paint_cols(f: &mut Files, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let c = f.lay.cols;
    if !cv.visible(c.0, c.1, c.2, c.3) {
        return lite_ui::geom::keep_hits(hits, &f.prev_hits, c);
    }
    let l = &f.lay;
    let name_x = row_span(f).0 + NAME_X;
    let cols = [
        (SortKey::Name, "plugin.files.column.name", name_x, l.col_size - SIZE_W - name_x - 8.0, false),
        (SortKey::Size, "plugin.files.column.size", l.col_size - SIZE_W, SIZE_W, true),
        (SortKey::Modified, "plugin.files.column.modified", l.col_when, 150.0, false),
    ];
    let shown = &cols[..if l.show_when { 3 } else { 2 }];
    let heads: Vec<ColumnHead> = shown.iter().enumerate().map(|(i, &(key, label, x, w, end))| ColumnHead { label: t(label), x, w, end, sorted: f.sort == key, hover: f.fx.get(Hit::Col(i as u8)) }).collect();
    parts::column_heads(cv, &mut f.text, c.1, c.3, &heads);
    let ink = theme::current().accent_ink();
    for (i, h) in heads.iter().enumerate() {
        hits.push(((h.x, c.1, h.w, c.3), Hit::Col(i as u8)));
        if h.sorted {
            let w = f.text.width(h.label, parts::SMALL, Weight::Bold);
            let x = if h.end { h.x + h.w - w - 10.0 } else { h.x + w + 10.0 };
            let ic: IconFn = if f.desc { icons::chevron_down } else { icons::chevron_up };
            ic(cv, x, c.1 + c.3 / 2.0, 12.0, ink);
        }
    }
}

/// Where the name starts in a row of the list, and the width of the sizes.
const NAME_X: f32 = 46.0;
const SIZE_W: f32 = 90.0;

/// Whether entry `idx` is cut (it shows faded until pasted).
fn is_cut(f: &Files, e: &Entry) -> bool {
    f.clip.as_ref().is_some_and(|c| c.op == ClipOp::Cut && model::abs(&f.home, &e.rel).is_some_and(|p| c.items.contains(&p)))
}

fn paint_list(f: &mut Files, cv: &mut Canvas) {
    let th = theme::current();
    let body = f.lay.body;
    let off = f.scroll.offset();
    let (fg, muted, faint) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.faint"));
    let first = ((off / ROW).floor() as usize).min(f.order.len());
    let last = (((off + body.3) / ROW).ceil() as usize + 1).min(f.order.len());
    let today = gallery::today();
    let drop = match &f.drag {
        Drag::Move { target, .. } => target.clone(),
        _ => None,
    };
    let any_cut = f.clip.as_ref().is_some_and(|c| c.op == ClipOp::Cut);
    let (x0, x1) = row_span(f);
    for k in first..last {
        let idx = f.order[k];
        let r = (x0, body.1 + k as f32 * ROW - off, x1 - x0, ROW);
        if !cv.visible(r.0, r.1, r.2, r.3) {
            continue;
        }
        let e = &f.entries[idx];
        row_ground(cv, r, f.sel.contains(&e.rel), f.fx.get(Hit::Entry(idx as u32)));
        if drop.as_deref() == Some(e.rel.as_str()) {
            drop_ring(cv, r, lite_ui::data::row_radius());
        }
        let cut = any_cut && is_cut(f, e);
        let ic = if cut { faint } else if e.dir { folder_blue() } else { fg };
        draw_icon(cv, entry_icon(e), r.0 + NAV_ICON_X, r.1 + ROW / 2.0, 18.0, ic);
        let (fg, muted) = if cut { (faint, faint) } else { (fg, muted) };
        let room = f.lay.col_size - SIZE_W - (r.0 + NAME_X) - 8.0;
        f.text.draw_fit(cv, &e.name, r.0 + NAME_X, line_at(r.1, r.3, 14.0), 14.0, Weight::Regular, fg, room);
        if f.labels.len() != f.entries.len() || f.labels_day != today {
            f.labels = vec![None; f.entries.len()];
            f.labels_day = today;
        }
        let (size, when) = f.labels[idx].get_or_insert_with(|| {
            let e = &f.entries[idx];
            let size = if e.dir {
                match e.count {
                    Some(n) => lite_ui::i18n::tp("plugin.files.status.items", n as i64, &[]),
                    None => "—".into(),
                }
            } else {
                model::format_size(e.size)
            };
            (size, crate::ops::when_label(e.modified, today))
        });
        let y = line_at(r.1, r.3, parts::SMALL);
        f.text.draw_right(cv, size, f.lay.col_size, y, parts::SMALL, Weight::Regular, muted);
        if f.lay.show_when {
            f.text.draw_fit(cv, when, f.lay.col_when, y, parts::SMALL, Weight::Regular, muted, 150.0);
        }
    }
}

fn paint_grid(f: &mut Files, cv: &mut Canvas, want: &mut Vec<Req>) {
    let th = theme::current();
    let body = f.lay.body;
    let off = f.scroll.offset();
    let dy = body.1 - off;
    let (fg, faint) = (th.color("palette.text"), th.color("palette.faint"));
    // The dates over the files, in the order of the last change.
    let today = gallery::today();
    for &(y, when) in &f.gallery.heads {
        let y = y + dy;
        if y + gallery::HEAD_H < body.1 || y > body.1 + body.3 {
            continue;
        }
        let label = match when {
            gallery::When::Today => t("plugin.files.group.today").to_string(),
            gallery::When::Yesterday => t("plugin.files.group.yesterday").to_string(),
            gallery::When::Week => t("plugin.files.group.week").to_string(),
            gallery::When::Undated => t("plugin.files.group.undated").to_string(),
            gallery::When::Day(d) => crate::ops::date_label(d, today),
            gallery::When::Month(d) => crate::ops::month_label(d),
        };
        f.text.draw(cv, &label, body.0 + f.lay.pad + gallery::PAD_X, line_at(y, gallery::HEAD_H, 15.0), 15.0, Weight::Bold, fg);
    }
    let drop = match &f.drag {
        Drag::Move { target, .. } => target.clone(),
        _ => None,
    };
    let any_cut = f.clip.as_ref().is_some_and(|c| c.op == ClipOp::Cut);
    let cells: Vec<gallery::Cell> = f.gallery.visible(off - 40.0, off + body.3 + 40.0).copied().collect();
    let (soft, soft2) = (th.color("palette.soft"), th.color("palette.soft2"));
    let (cell_r, box_r) = (th.round(CELL_R), th.round(BOX_R));
    for c in cells {
        let e = &f.entries[c.idx];
        let r = (c.x, c.y + dy, c.w, c.h);
        if !cv.visible(r.0, r.1, r.2, r.3) {
            continue;
        }
        let hover = f.fx.get(Hit::Entry(c.idx as u32));
        if f.sel.contains(&e.rel) {
            fill_rrect(cv, r.0, r.1, r.2, r.3, cell_r, soft2);
        } else if hover > 0.004 {
            fill_rrect(cv, r.0, r.1, r.2, r.3, cell_r, color::fade(soft, hover));
        }
        let cut = any_cut && is_cut(f, e);
        let (x, y, w, h) = c.picture();
        let y = y + dy;
        let (mx, my) = (x + w / 2.0, y + h / 2.0);
        // The picture, the first page, or a glyph on the box.
        let (px, py, pw, ph) = match c.kind {
            Kind::Page => {
                let ar = gallery::aspect_of(e);
                let sh = (h - 12.0).min((w - 16.0) / ar).round();
                let sw = (sh * ar).round();
                ((mx - sw / 2.0).round(), (my - sh / 2.0).round(), sw, sh)
            }
            _ => (x, y, w, h),
        };
        let (exact, pm) = match c.kind {
            Kind::Media | Kind::Page => thumb(f.thumbs.as_mut(), e, pw, ph, cv.scale()),
            _ => (true, None),
        };
        if !exact {
            ask(f.thumbs.as_ref(), &f.home, e, pw, ph, cv.scale(), if c.kind == Kind::Media { box_r } else { 0.0 }, want);
        }
        if c.kind != Kind::Media || pm.is_none() {
            let ground = if c.kind == Kind::Folder { color::fade(color::oklch(0.62, 0.09, 250.0), 0.25) } else { soft };
            fill_rrect(cv, x, y, w, h, box_r, ground);
        }
        match pm {
            Some(pm) if c.kind == Kind::Media => media::artwork(cv, (x, y, w, h), Some(&pm), "", Shape::Square),
            Some(pm) => {
                // The sheet and its shadow are drawn once per size and copied.
                let sheet = page_sheet(&mut f.sheets, pw as u32, ph as u32);
                blend_pixmap_px(cv, sheet.as_ref(), 0, 0, sheet.width(), sheet.height(), px as i32 - SHEET_PAD as i32, py as i32 - SHEET_PAD as i32);
                media::artwork(cv, (px, py, pw, ph), Some(&pm), "", Shape::Square);
            }
            None => {
                let (size, ink) = if c.kind == Kind::Folder { (FOLDER_GLYPH, folder_blue()) } else { (FILE_GLYPH, fg) };
                draw_icon(cv, entry_icon(e), mx, my, size, if cut { faint } else { ink });
            }
        }
        if cut {
            fill_rrect(cv, x, y, w, h, box_r, with_alpha(th.color("palette.panel"), 0.5));
        }
        if drop.as_deref() == Some(e.rel.as_str()) {
            drop_ring(cv, r, cell_r);
        }
        let ink = if cut { faint } else { fg };
        let (one, two) = name_lines(&f.text, &e.name, w);
        let top = y + h + gallery::NAME_GAP;
        for (k, line) in [Some(one), two].into_iter().flatten().enumerate() {
            f.text.draw_center(cv, &line, mx, line_at(top + k as f32 * gallery::NAME_H, gallery::NAME_H, gallery::NAME), gallery::NAME, Weight::Regular, ink);
        }
    }
}

/// A name in the lines it takes under its box, two at the most: broken at a space where
/// there is one, inside a word that is longer than the line, cut at the end of the second.
fn name_lines(text: &Text, name: &str, room: f32) -> (String, Option<String>) {
    const S: f32 = gallery::NAME;
    if text.width(name, S, Weight::Regular) <= room {
        return (name.to_string(), None);
    }
    let (mut end, mut space) = (0, 0);
    for (i, c) in name.char_indices() {
        let next = i + c.len_utf8();
        if text.width(&name[..next], S, Weight::Regular) > room {
            break;
        }
        end = next;
        if c.is_whitespace() {
            space = next;
        }
    }
    let at = if space > 0 { space } else { end };
    if at == 0 {
        return (text.fit(name, S, Weight::Regular, room), None);
    }
    (name[..at].trim_end().to_string(), Some(text.fit(name[at..].trim_start(), S, Weight::Regular, room)))
}

/// The thumbnail of `e` for a box, in device pixels, and whether it is the
/// exact one; another size stands in, stretched, while a resize goes on.
fn thumb(thumbs: Option<&mut Thumbs>, e: &Entry, w: f32, h: f32, k: f32) -> (bool, Option<std::rc::Rc<Pixmap>>) {
    let Some(t) = thumbs else { return (true, None) };
    let (w, h) = ((w * k).round() as u32, (h * k).round() as u32);
    match t.get(&e.rel, w, h) {
        Some(pm) => (true, Some(pm)),
        None => (false, t.near(&e.rel, w, h)),
    }
}

/// Adds a missing thumbnail to what is asked for, unless the file gave none.
#[allow(clippy::too_many_arguments)]
fn ask(thumbs: Option<&Thumbs>, home: &std::path::Path, e: &Entry, w: f32, h: f32, k: f32, round: f32, want: &mut Vec<Req>) {
    if thumbs.is_some_and(|t| t.failed(&e.rel, e.modified)) {
        return;
    }
    let Some(path) = model::abs(home, &e.rel) else { return };
    let src = match e.class {
        Class::Video => Source::Video,
        Class::Pdf => Source::Pdf,
        _ => Source::Image,
    };
    want.push(Req { rel: e.rel.clone(), path, len: e.size, mtime: e.modified, w: (w * k).round() as u32, h: (h * k).round() as u32, src, round: round * k });
}

/// Room around a page sheet for its shadow.
const SHEET_PAD: u32 = 6;

/// A blank page `w` x `h` with its soft shadow, kept by size (a folder of
/// documents shows a few sizes only).
fn page_sheet(cache: &mut std::collections::HashMap<(u32, u32), Pixmap>, w: u32, h: u32) -> &Pixmap {
    if cache.len() > 24 && !cache.contains_key(&(w, h)) {
        cache.clear();
    }
    cache.entry((w, h)).or_insert_with(|| {
        let p = SHEET_PAD as f32;
        let mut pm = Pixmap::new(w + 2 * SHEET_PAD, h + 2 * SHEET_PAD + 2).unwrap_or_else(|| Pixmap::new(1, 1).expect("1 px"));
        let (pw, ph) = (pm.width(), pm.height());
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, pw, ph);
        shadow(&mut cv, p, p, w as f32, h as f32, 3.0, 3, 0.05, 2.0);
        fill_rrect(&mut cv, p, p, w as f32, h as f32, 3.0, rgba(252, 252, 250, 1.0));
        pm
    })
}

pub fn with_alpha(c: Color, a: f32) -> Color {
    Color::from_rgba(c.red(), c.green(), c.blue(), a).unwrap_or(c)
}

fn paint_empty(f: &mut Files, cv: &mut Canvas, body: R) {
    let q = f.search.text().trim().to_string();
    let (icon, title, text): (&str, String, String) = if f.searching {
        ("ui/search", t("plugin.files.empty.noResults").into(), lite_ui::i18n::tf("plugin.files.empty.noMatch", &[("query", &q)]))
    } else if model::is_trash(&f.cwd) {
        ("ui/trash", t("plugin.files.empty.trash").into(), String::new())
    } else if f.cwd == RECENT {
        ("ui/history", t("plugin.files.empty.recent").into(), t("plugin.files.empty.recentHint").into())
    } else if f.filter != TypeFilter::All && !f.entries.is_empty() {
        ("ui/folder-open", t("plugin.files.empty.filter").into(), String::new())
    } else {
        ("ui/folder-open", t("plugin.files.empty.folder").into(), String::new())
    };
    f.empty.paint_in(cv, &mut f.text, body, icon, &title, &text);
}

pub fn status_text(f: &Files) -> (String, String) {
    let n = f.order.len();
    let count = lite_ui::i18n::tp("plugin.files.status.items", n as i64, &[]);
    let sel = f.sel.len();
    let left = if sel > 0 { lite_ui::i18n::tf("plugin.files.status.countSelected", &[("count", &count), ("selected", &sel.to_string())]) } else { count };
    let bytes: u64 = if sel > 0 { f.entries.iter().filter(|e| !e.dir && f.sel.contains(&e.rel)).map(|e| e.size).sum() } else { 0 };
    (left, if bytes > 0 { model::format_size(bytes) } else { String::new() })
}

/// What is selected, over the foot of the folder: only while there is more than one, or
/// while things are being picked.
fn paint_status(f: &mut Files, cv: &mut Canvas) {
    let s = f.lay.status;
    if (f.sel.len() < 2 && !f.select_mode) || !cv.visible(s.0, s.1, s.2, s.3) {
        return;
    }
    let th = theme::current();
    let (left, right) = status_text(f);
    let line = if right.is_empty() { left } else { format!("{left} · {right}") };
    let w = (f.text.width(&line, 13.0, Weight::Medium) + 28.0).min(s.2);
    shadow(cv, s.0, s.1, w, s.3, s.3 / 2.0, 3, 0.08, 2.0);
    fill_rrect(cv, s.0, s.1, w, s.3, s.3 / 2.0, th.color("palette.accent"));
    f.text.draw_fit(cv, &line, s.0 + 14.0, line_at(s.1, s.3, 13.0), 13.0, Weight::Medium, th.color("palette.on_accent"), w - 28.0);
}

fn paint_drag(f: &mut Files, cv: &mut Canvas) {
    let Drag::Move { x, y, .. } = f.drag else { return };
    let th = theme::current();
    let n = f.sel.len().max(1);
    let label = lite_ui::i18n::tp("plugin.files.status.items", n as i64, &[]);
    let w = f.text.width(&label, 12.5, Weight::Medium) + 22.0;
    let r = (x + 14.0, y + 10.0, w, 26.0);
    shadow(cv, r.0, r.1, r.2, r.3, 13.0, 3, 0.08, 2.0);
    fill_rrect(cv, r.0, r.1, r.2, r.3, 13.0, th.color("palette.accent"));
    f.text.draw(cv, &label, r.0 + 11.0, baseline(r, 12.5), 12.5, Weight::Medium, th.color("palette.on_accent"));
}

/// The area the drag chip covers (to repaint it as it moves).
pub fn drag_area(f: &Files, x: f32, y: f32) -> R {
    let n = f.sel.len().max(1);
    let label = lite_ui::i18n::tp("plugin.files.status.items", n as i64, &[]);
    let w = f.text.width(&label, 12.5, Weight::Medium) + 22.0;
    (x + 4.0, y, w + 30.0, 46.0)
}

fn paint_menu(f: &mut Files, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    if let Some((m, _)) = &f.menu {
        hits.push((m.area(), Hit::Modal));
        m.paint(cv, &mut f.text);
    }
}

// ---------- dialogs ----------

pub fn paint_dialogs(f: &mut Files, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let win = (f.w, f.h);
    let full = (0.0, 0.0, f.w, f.h);
    let n = f.dialogs.len();
    for i in 0..n {
        let top = i + 1 == n;
        let mut local: Vec<(R, Hit)> = Vec::new();
        let fx = &f.fx;
        let h = |d: DHit| if top { fx.get(Hit::Dlg(d)) } else { 0.0 };
        match &f.dialogs[i] {
            Dialog::Confirm(c, _) => {
                c.paint(cv, &mut f.text, full, [h(DHit::ConfirmCancel), h(DHit::ConfirmOk)]);
                local.push((full, Hit::Modal));
                local.push((c.cancel_r, Hit::Dlg(DHit::ConfirmCancel)));
                local.push((c.ok_r, Hit::Dlg(DHit::ConfirmOk)));
            }
            Dialog::Prompt(p, _) => {
                p.paint(cv, &mut f.text, full, [h(DHit::PromptCancel), h(DHit::PromptOk)]);
                local.push((full, Hit::Modal));
                local.push((p.field_r, Hit::Dlg(DHit::PromptField)));
                local.push((p.cancel_r, Hit::Dlg(DHit::PromptCancel)));
                local.push((p.ok_r, Hit::Dlg(DHit::PromptOk)));
            }
            Dialog::Props(p) => {
                p.modal.paint(cv, &mut f.text, win, &p.title, h(DHit::PropsClose));
                local.push((full, Hit::Modal));
                local.push((p.modal.close, Hit::Dlg(DHit::PropsClose)));
                let b = p.modal.body;
                let fg = theme::current().color("palette.text");
                clipped(cv, b, |cv| p.kv.paint(cv, &mut f.text, b.0, b.1, b.2, |_| 0.0, |_| fg));
            }
            Dialog::Look(_) => {
                local.push((full, Hit::Modal));
                lite_ui::overlay::veil(cv, full);
                let place = file_place(f);
                look::paint::paint(&mut f.preview, cv, &mut f.text, f.thumbs.as_mut(), &f.fx, place.as_deref(), ("", ""), &mut local, top);
            }
            Dialog::Share(d) => {
                let sheet = d.sheet();
                sheet.paint(cv, &mut f.text, &|s| if top { fx.get(Hit::Share(s)) } else { 0.0 });
                local.push((full, Hit::Modal));
                local.extend(sheet.hits().into_iter().map(|(r, s)| (r, Hit::Share(s))));
            }
        }
        if top {
            hits.extend(local);
        }
    }
}

/// Places a Properties modal for its rows.
pub fn place_props(text: &Text, win: (f32, f32), p: &mut crate::Props) {
    let bw = Modal::body_width(win.0, false);
    let h = p.kv.layout(text, p.rows.iter().map(|(k, v)| (k.as_str(), v.as_str())), bw, 0.0);
    p.modal = Modal::place(win, false, h);
}
