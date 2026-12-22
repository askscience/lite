//! Layout and painting of the Files window. Painting reads the layout made
//! in `layout` and `Files::layout_content` and draws only what is in view:
//! the list paints the rows of the scrolled range, the gallery the cells its
//! layout finds there (a binary search), and the thumbnails missing from
//! that range are asked for once.

use lite_ui::button::{icon_button, tool_button};
use lite_ui::canvas::{blend_pixmap_px, clipped, fill_rect, fill_ring, fill_rrect, shadow};
use lite_ui::compact::is_compact;
use lite_ui::data::{nav_row, row_hover, selected_fill, NAV_ICON_X};
use lite_ui::feedback::Tone;
use lite_ui::field::{self, SEARCH_H};
use lite_ui::icons::{self, IconFn};
use lite_ui::overlay::Modal;
use lite_ui::panes::{self, Frame};
use lite_ui::tabs::{self, Tab};
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{icon, rgba, theme, widgets, Canvas, Text, Weight, R};

use crate::gallery::{self, Kind};
use crate::model::{self, Class, ClipOp, Entry, SortKey, TypeFilter, RECENT};
use crate::thumbs::{Req, Source};
use crate::{t, DHit, Dialog, Drag, Files, Hit, LookBody, Pane, PlaceKind, ViewMode, COLHEAD, HEADER, ROW, SIDE_OPEN, SIDE_RAIL, STATUS};

macro_rules! glyphs {
    ($($f:ident => $name:literal,)*) => {
        $(pub fn $f(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
            icon::draw(cv, $name, cx, cy, s, c);
        })*
    };
}

glyphs! {
    ic_video => "ui/video",
    ic_eject => "ui/eject",
    ic_folder_open => "ui/folder-open",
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

/// The base set draws every special folder alike, so the places name theirs
/// by content instead (LiteAura's `CONTENT_GLYPHS`); a coloured set keeps them.
pub fn place_icon(name: &'static str) -> &'static str {
    if name == "ui/folder" || icon::exists(name) {
        return name;
    }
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
        Class::Pdf => "ui/doc",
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
    if !icon::draw(cv, name, cx, cy, s, c) {
        let fallback = if name.starts_with("ui/folder") { "ui/folder" } else { "ui/file" };
        icon::draw(cv, fallback, cx, cy, s, c);
    }
}

/// The gallery's padding (x, top) for a body `w` wide.
pub fn gallery_pad(w: f32) -> (f32, f32) {
    if w < 560.0 {
        (6.0, 8.0)
    } else {
        (22.0, 12.0)
    }
}

pub fn baseline(r: R, size: f32) -> f32 {
    (r.1 + r.3 / 2.0 + size * 0.36).round()
}

fn filter_tabs() -> [Tab<'static>; 4] {
    [
        Tab { label: t("plugin.files.filter.all"), icon: icons::grid },
        Tab { label: t("plugin.files.filter.photo"), icon: icons::image },
        Tab { label: t("plugin.files.filter.video"), icon: ic_video },
        Tab { label: t("plugin.files.filter.doc"), icon: icons::doc },
    ]
}

fn filter_index(f: TypeFilter) -> usize {
    TypeFilter::ALL.iter().position(|x| *x == f).unwrap_or(0)
}

// ---------- layout ----------

pub fn layout(f: &mut Files) {
    let (w, h) = (f.w, f.h);
    let compact = is_compact(w);
    let stacked = f.panes.is_stacked();
    let mut l = crate::Lay { compact, stacked, ..Default::default() };
    let cy = HEADER / 2.0;
    let btn = |x: f32| (x, cy - 17.0, 34.0, 34.0);
    // The window controls come first (lite-ui's chrome): the header starts after them.
    let left = lite_ui::chrome::INSET;
    let drive = model::volume_id(&f.cwd).and_then(|id| f.volumes.iter().find(|v| v.id == id)).map(|v| v.label.clone());
    l.crumb_items = model::crumbs(&f.cwd, f.home_label(), t("plugin.files.place.trash"), t("plugin.files.place.recent"), drive.as_deref());
    let places_pane = stacked && f.panes.top() == Pane::Places && !f.panes.running();
    if compact {
        l.more = btn(w - 8.0 - 34.0);
        let mut right = l.more.0 - 4.0;
        if f.select_mode {
            l.done = btn(right - 34.0);
            right = l.done.0 - 4.0;
        }
        let mut x = left;
        if stacked && f.panes.top() == Pane::Folder {
            l.pane_back = (left - 2.0, cy - 16.0, 32.0, 32.0);
            x = left + 34.0;
        }
        if places_pane {
            l.title = t("plugin.files.appName").to_string();
        } else {
            let sw = (right - x - 8.0).min(220.0);
            let open = f.search.focused || !f.search.is_empty();
            if open {
                l.search = (x, cy - SEARCH_H / 2.0, (right - x - 4.0).max(60.0), SEARCH_H);
            } else {
                l.search = (right - 34.0, cy - 17.0, 34.0, 34.0);
                let name_w = (l.search.0 - 6.0 - x).max(0.0);
                l.path_menu = (x, cy - 16.0, name_w, 32.0);
                let _ = sw;
            }
        }
    } else {
        l.back = btn(left - 4.0);
        l.fwd = btn(left + 32.0);
        l.more = btn(w - 8.0 - 34.0);
        let mut right = l.more.0 - 2.0;
        if f.select_mode {
            l.done = btn(right - 34.0);
            right = l.done.0 - 2.0;
        }
        l.view_menu = (right - 22.0, cy - 17.0, 22.0, 34.0);
        l.view_toggle = btn(l.view_menu.0 - 34.0);
        let room = l.view_toggle.0 - 8.0 - 86.0;
        let sw = (room * 0.32).clamp(150.0, 260.0);
        l.search = (l.view_toggle.0 - 10.0 - sw, cy - SEARCH_H / 2.0, sw, SEARCH_H);
        let tabs = filter_tabs();
        let lw = (l.search.0 - 10.0 - 86.0 - 160.0).clamp(4.0 * 34.0, 4.0 * 104.0);
        let mut fr = (l.search.0 - 10.0 - lw, cy - 16.0, lw, 32.0);
        l.filter_labels = tabs::labels_fit(&f.text, fr, &tabs);
        if !l.filter_labels {
            fr = (l.search.0 - 10.0 - 4.0 * 34.0, cy - 16.0, 4.0 * 34.0, 32.0);
        }
        l.filter = fr;
        let end = l.filter.0 - 12.0;
        layout_crumbs(f, &mut l, left + 72.0, end);
    }
    // Panes.
    let top = HEADER;
    if stacked {
        l.side = (0.0, top, w, h - top);
        l.main = (0.0, top, w, h - top);
    } else {
        let sw = if f.places_open { SIDE_OPEN } else { SIDE_RAIL };
        l.side = (0.0, top, sw, h - top);
        l.main = (sw + 1.0, top, w - sw - 1.0, h - top);
    }
    let m = l.main;
    l.status = (m.0, m.1 + m.3 - STATUS, m.2, STATUS);
    if f.view == ViewMode::List {
        l.cols = (m.0, m.1, m.2, COLHEAD);
        l.body = (m.0, m.1 + COLHEAD, m.2, m.3 - COLHEAD - STATUS);
    } else {
        l.cols = (m.0, m.1, 0.0, 0.0);
        l.body = (m.0, m.1, m.2, m.3 - STATUS);
    }
    l.show_when = l.body.2 >= 480.0;
    let right = l.body.0 + l.body.2 - 20.0;
    l.col_when = if l.show_when { right - 150.0 } else { right };
    l.col_size = if l.show_when { l.col_when - 18.0 } else { right };
    // Places.
    let open = stacked || f.places_open;
    let s = l.side;
    let mut y = s.1 + 8.0;
    for p in &f.places {
        if p.kind == PlaceKind::Sep {
            l.places.push((s.0 + 12.0, y, s.2 - 24.0, 13.0));
            y += 13.0;
        } else if open {
            l.places.push((s.0 + 8.0, y, s.2 - 16.0, 34.0));
            y += 36.0;
        } else {
            l.places.push((s.0 + 8.0, y, s.2 - 16.0, 38.0));
            y += 40.0;
        }
    }
    let foot = if stacked { 0.0 } else { 52.0 };
    f.side_scroll.layout(y - s.1 + 8.0, s.3 - foot);
    l.rail_toggle = if stacked { (0.0, 0.0, 0.0, 0.0) } else { (s.0 + 12.0, s.1 + s.3 - 44.0, 36.0, 36.0) };
    f.lay = l;
}

fn layout_crumbs(f: &Files, l: &mut crate::Lay, x0: f32, x1: f32) {
    let items = &l.crumb_items;
    let n = items.len();
    let widths: Vec<f32> = items.iter().enumerate().map(|(i, (s, _))| f.text.width(s, 13.5, if i + 1 == n { Weight::Medium } else { Weight::Regular }) + 16.0).collect();
    const SEP: f32 = 14.0;
    const CHEV: f32 = 22.0;
    let total: f32 = widths.iter().sum::<f32>() + SEP * n.saturating_sub(1) as f32 + CHEV;
    let room = (x1 - x0).max(0.0);
    let cy = HEADER / 2.0;
    let mut first = 0;
    let mut ellipsis = false;
    if total > room && n > 1 {
        // "… / parent / current": drop crumbs from the left until it fits.
        let ell = f.text.width("…", 13.5, Weight::Regular) + 16.0 + SEP;
        let mut used = total + ell;
        while first < n - 1 && used > room {
            used -= widths[first] + SEP;
            first += 1;
        }
        ellipsis = first > 0;
    }
    let mut x = x0;
    if ellipsis {
        let ew = f.text.width("…", 13.5, Weight::Regular) + 16.0;
        l.path_menu = (x, cy - 15.0, ew, 30.0);
        x += ew + SEP;
    }
    for (i, &wi) in widths.iter().enumerate().take(n).skip(first) {
        let w = if i + 1 == n { wi.min((x1 - x - CHEV).max(30.0)) } else { wi };
        l.crumbs.push(((x, cy - 15.0, w, 30.0), i));
        x += w + if i + 1 < n { SEP } else { 0.0 };
    }
    if !ellipsis && f.cwd != RECENT {
        l.path_menu = (x, cy - 15.0, CHEV, 30.0);
    }
}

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
    paint_header(f, cv, &mut hits);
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
        let s = f.lay.side;
        fill_rect(cv, s.0 + s.2, s.1, 1.0, s.3, th.color("control.separator"));
        paint_pane(f, cv, &mut hits, &mut want, Pane::Folder);
    }
    f.modal_from = hits.len();
    paint_drag(f, cv);
    paint_menu(f, cv, &mut hits);
    paint_dialogs(f, cv, &mut hits, &mut want);
    f.toast.paint(cv, &mut f.text);
    f.hits = hits;
    ask_thumbs(f, want);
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

fn paint_header(f: &mut Files, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let th = theme::current();
    let (fg, muted, faint) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.faint"));
    let w = f.w;
    let cy = HEADER / 2.0;
    if cv.visible(0.0, 0.0, w, HEADER) {
        fill_rect(cv, 0.0, HEADER - 1.0, w, 1.0, th.color("control.separator"));
    }
    let l = &f.lay;
    let fx = &f.fx;
    let tool = |cv: &mut Canvas, r: R, icon: IconFn, color: Color, h: Hit| {
        tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 32.0, icon, color, fx.get(h));
    };
    if l.back.2 > 0.0 {
        let on = !f.history.back.is_empty();
        hits.push((l.back, Hit::Back));
        tool(cv, l.back, icons::arrow_left, if on { muted } else { faint }, Hit::Back);
        let on = !f.history.forward.is_empty();
        hits.push((l.fwd, Hit::Fwd));
        let r = l.fwd;
        if cv.visible(r.0, r.1, r.2, r.3) {
            icon_button(cv, r.0 + r.2 / 2.0, cy, 32.0, fx.get(Hit::Fwd));
            mirrored_icon(cv, "ui/arrow-left", r.0 + r.2 / 2.0, cy, 19.0, if on { muted } else { faint });
        }
    }
    if l.pane_back.2 > 0.0 {
        hits.push((l.pane_back, Hit::PaneBack));
        panes::back_button(cv, l.pane_back.0 + l.pane_back.2 / 2.0, cy, fx.get(Hit::PaneBack));
    }
    if !l.title.is_empty() {
        f.text.draw(cv, &l.title, 16.0, cy + 5.0, 15.0, Weight::Medium, fg);
    }
    // The path.
    let n = l.crumb_items.len();
    if l.compact {
        let r = l.path_menu;
        if r.2 > 30.0 {
            hits.push((r, Hit::PathMenu));
            widgets::highlight(cv, r, 8.0, 0.07, fx.get(Hit::PathMenu));
            let label = l.crumb_items.last().map(|c| c.0.as_str()).unwrap_or("");
            let end = f.text.draw_fit(cv, label, r.0 + 6.0, baseline(r, 14.5), 14.5, Weight::Medium, fg, r.2 - 30.0);
            if f.cwd != RECENT || n > 1 {
                icons::chevron_down(cv, end + 10.0, cy, 14.0, muted);
            }
        }
    } else {
        for (k, &(r, i)) in l.crumbs.iter().enumerate() {
            let current = i + 1 == n;
            let h = Hit::Crumb(i as u16);
            if !(current && f.cwd == RECENT) {
                hits.push((r, if current { Hit::PathMenu } else { h }));
            }
            let hover = fx.get(if current { Hit::PathMenu } else { h });
            widgets::highlight(cv, r, 8.0, 0.07, hover);
            let label = &l.crumb_items[i].0;
            let wgt = if current { Weight::Medium } else { Weight::Regular };
            let color = if current || hover > 0.5 { fg } else { muted };
            f.text.draw_fit(cv, label, r.0 + 8.0, baseline(r, 13.5), 13.5, wgt, color, r.2 - 16.0);
            if !current {
                f.text.draw(cv, "/", r.0 + r.2 + 3.0, baseline(r, 13.5), 13.5, Weight::Regular, faint);
            }
            let _ = k;
        }
        let pm = l.path_menu;
        if pm.2 > 0.0 {
            hits.push((pm, Hit::PathMenu));
            let first = l.crumbs.first().map(|c| c.0 .0).unwrap_or(0.0);
            if pm.0 < first {
                widgets::highlight(cv, pm, 8.0, 0.07, fx.get(Hit::PathMenu));
                f.text.draw(cv, "…", pm.0 + 8.0, baseline(pm, 13.5), 13.5, Weight::Regular, muted);
                f.text.draw(cv, "/", pm.0 + pm.2 + 3.0, baseline(pm, 13.5), 13.5, Weight::Regular, faint);
            } else {
                icons::chevron_down(cv, pm.0 + pm.2 / 2.0, cy, 14.0, muted);
            }
        }
        // The type filter.
        let tabs = filter_tabs();
        for i in 0..4 {
            hits.push((tabs::rect(l.filter, 4, i), Hit::Filter(i as u8)));
        }
        tabs::paint(cv, &mut f.text, l.filter, &tabs, filter_index(f.filter), l.filter_labels, |i| fx.get(Hit::Filter(i as u8)));
        // The view switch.
        hits.push((l.view_toggle, Hit::ViewToggle));
        tool(cv, l.view_toggle, if f.view == ViewMode::Grid { icons::grid } else { icons::list }, muted, Hit::ViewToggle);
        hits.push((l.view_menu, Hit::ViewMenu));
        let r = l.view_menu;
        widgets::highlight(cv, r, 8.0, 0.08, fx.get(Hit::ViewMenu));
        icons::chevron_down(cv, r.0 + r.2 / 2.0, cy, 13.0, muted);
    }
    // The search.
    let s = l.search;
    if s.2 > 40.0 {
        hits.push((s, Hit::Search));
        let parts = field::search_bar(cv, &mut f.text, s, &f.search, t("plugin.files.search.placeholder"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
        if let Some(c) = parts.clear {
            hits.push((c, Hit::SearchClear));
        }
    } else if s.2 > 0.0 {
        hits.push((s, Hit::Search));
        tool(cv, s, icons::search, muted, Hit::Search);
    }
    if l.done.2 > 0.0 {
        hits.push((l.done, Hit::Done));
        tool(cv, l.done, icons::check, th.color("palette.accent"), Hit::Done);
    }
    hits.push((l.more, Hit::More));
    tool(cv, l.more, icons::more, muted, Hit::More);
}

/// An icon drawn mirrored (Forward is Back's arrow turned round, as in LiteAura).
fn mirrored_icon(cv: &mut Canvas, name: &str, cx: f32, cy: f32, s: f32, c: Color) {
    let side = s.round() as u32;
    let Some(pm) = icon::pixmap(name, side, c) else { return };
    let (x0, y0) = ((cx - side as f32 / 2.0).round() as i32, (cy - side as f32 / 2.0).round() as i32);
    if let Some(mut flip) = lite_ui::tiny_skia::Pixmap::new(pm.width(), pm.height()) {
        let w = pm.width() as usize;
        let src = pm.data();
        let dst = flip.data_mut();
        for row in 0..pm.height() as usize {
            for col in 0..w {
                let (si, di) = ((row * w + col) * 4, (row * w + (w - 1 - col)) * 4);
                dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
        blend_pixmap_px(cv, flip.as_ref(), 0, 0, flip.width(), flip.height(), x0, y0);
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
    if !cv.visible(s.0, s.1, s.2, s.3) {
        return lite_ui::geom::keep_hits(hits, &f.prev_hits, s);
    }
    let open = f.lay.stacked || f.places_open;
    let off = f.side_scroll.offset();
    let foot = if f.lay.stacked { 0.0 } else { 52.0 };
    let view = (s.0, s.1, s.2, s.3 - foot);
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
                fill_rect(cv, r.0, (r.1 + r.3 / 2.0).round(), r.2, 1.0, th.color("control.separator"));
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
                let label = f.text.fit(&p.label, 13.5, Weight::Medium, room);
                let fg = nav_row(cv, &mut f.text, r, &label, "", Tone::Neutral, active, hover);
                let fg = if missing { faint } else { fg };
                draw_icon(cv, p.icon, r.0 + NAV_ICON_X, r.1 + r.3 / 2.0, 18.0, if active { th.color("palette.accent") } else { fg });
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
                let radius = th.num("style.control_radius").min(r.3 / 2.0);
                if active {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, selected_fill());
                } else {
                    widgets::highlight(cv, r, radius, 0.07, hover);
                }
                let c = if active { th.color("palette.accent") } else if missing { faint } else { muted };
                draw_icon(cv, p.icon, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 19.0, c);
            }
            if drop.as_deref() == Some(p.path.as_str()) && p.path != RECENT {
                drop_ring(cv, r, 8.0);
            }
        }
    };
    if direct {
        draw(cv);
    } else {
        clipped(cv, view, draw);
    }
    f.side_scroll.paint_bar(cv, view);
    let rt = f.lay.rail_toggle;
    if rt.2 > 0.0 {
        hits.push((rt, Hit::RailToggle));
        let ic: IconFn = if f.places_open { icons::chevron_left } else { icons::chevron_right };
        tool_button(cv, rt.0 + rt.2 / 2.0, rt.1 + rt.3 / 2.0, 32.0, ic, muted, f.fx.get(Hit::RailToggle));
    }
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
    let th = theme::current();
    let c = f.lay.cols;
    if !cv.visible(c.0, c.1, c.2, c.3) {
        return lite_ui::geom::keep_hits(hits, &f.prev_hits, c);
    }
    fill_rect(cv, c.0, c.1 + c.3 - 1.0, c.2, 1.0, th.color("control.separator"));
    let muted = th.color("palette.muted");
    let y = baseline(c, 12.0);
    let cols: [(SortKey, &str, f32, bool); 3] = [
        (SortKey::Name, t("plugin.files.column.name"), c.0 + 48.0, false),
        (SortKey::Size, t("plugin.files.column.size"), f.lay.col_size, true),
        (SortKey::Modified, t("plugin.files.column.modified"), f.lay.col_when, false),
    ];
    for (i, (key, label, x, right)) in cols.into_iter().enumerate() {
        if key == SortKey::Modified && !f.lay.show_when {
            continue;
        }
        let w = f.text.width(label, 12.0, Weight::Medium);
        let lx = if right { x - w - if f.sort == key { 16.0 } else { 0.0 } } else { x };
        let r = (lx - 8.0, c.1 + 3.0, w + 16.0 + if f.sort == key { 16.0 } else { 0.0 }, c.3 - 6.0);
        hits.push((r, Hit::Col(i as u8)));
        widgets::highlight(cv, r, 6.0, 0.07, f.fx.get(Hit::Col(i as u8)));
        let color = if f.sort == key { th.color("palette.text") } else { muted };
        f.text.draw(cv, label, lx, y, 12.0, Weight::Medium, color);
        if f.sort == key {
            let ic: IconFn = if f.desc { icons::chevron_down } else { icons::chevron_up };
            ic(cv, lx + w + 9.0, c.1 + c.3 / 2.0, 11.0, color);
        }
    }
}

/// Whether entry `idx` is cut (it shows faded until pasted).
fn is_cut(f: &Files, e: &Entry) -> bool {
    f.clip.as_ref().is_some_and(|c| c.op == ClipOp::Cut && model::abs(&f.home, &e.rel).is_some_and(|p| c.items.contains(&p)))
}

fn paint_list(f: &mut Files, cv: &mut Canvas) {
    let th = theme::current();
    let body = f.lay.body;
    let off = f.scroll.offset();
    let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
    let first = ((off / ROW).floor() as usize).min(f.order.len());
    let last = (((off + body.3) / ROW).ceil() as usize + 1).min(f.order.len());
    let today = gallery::today();
    let drop = match &f.drag {
        Drag::Move { target, .. } => target.clone(),
        _ => None,
    };
    let any_cut = f.clip.as_ref().is_some_and(|c| c.op == ClipOp::Cut);
    for k in first..last {
        let idx = f.order[k];
        let y = body.1 + 4.0 + k as f32 * ROW - off;
        let r = (body.0 + 8.0, y, body.2 - 16.0, ROW);
        if !cv.visible(r.0, r.1, r.2, r.3) {
            continue;
        }
        let e = &f.entries[idx];
        let selected = f.sel.contains(&e.rel);
        if selected {
            fill_rrect(cv, r.0, r.1, r.2, r.3, 8.0, selected_fill());
        } else {
            row_hover(cv, r, f.fx.get(Hit::Entry(idx as u32)));
        }
        if drop.as_deref() == Some(e.rel.as_str()) {
            drop_ring(cv, r, 8.0);
        }
        let cut = any_cut && is_cut(f, e);
        let (fg, muted) = if cut { (th.color("palette.faint"), th.color("palette.faint")) } else { (fg, muted) };
        let ic = if e.dir { accent } else { muted };
        draw_icon(cv, entry_icon(e), r.0 + 20.0, r.1 + ROW / 2.0, 18.0, if cut { muted } else { ic });
        let by = baseline(r, 13.5);
        let size_w = 90.0;
        let name_room = f.lay.col_size - size_w - (r.0 + 40.0) - 8.0;
        f.text.draw_fit(cv, &e.name, r.0 + 40.0, by, 13.5, Weight::Regular, fg, name_room);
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
        f.text.draw_right(cv, size, f.lay.col_size, baseline(r, 12.5), 12.5, Weight::Regular, muted);
        if f.lay.show_when {
            f.text.draw_fit(cv, when, f.lay.col_when, baseline(r, 12.5), 12.5, Weight::Regular, muted, 150.0);
        }
    }
}

fn paint_grid(f: &mut Files, cv: &mut Canvas, want: &mut Vec<Req>) {
    let th = theme::current();
    let body = f.lay.body;
    let off = f.scroll.offset();
    let dy = body.1 - off;
    let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
    let narrow = body.2 < 560.0;
    let (px, _) = gallery_pad(body.2);
    // Group headings.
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
        let up: String = label.chars().flat_map(char::to_uppercase).collect();
        f.text.draw(cv, &up, body.0 + px, (y + 11.0).round(), 10.5, Weight::Mono, muted);
    }
    let drop = match &f.drag {
        Drag::Move { target, .. } => target.clone(),
        _ => None,
    };
    let any_cut = f.clip.as_ref().is_some_and(|c| c.op == ClipOp::Cut);
    let cells: Vec<gallery::Cell> = f.gallery.visible(off - 40.0, off + body.3 + 40.0).copied().collect();
    let mut lines = Vec::new();
    for c in cells {
        let e = &f.entries[c.idx];
        let (x, y, w, h) = (c.x, c.y + dy, c.w, c.h);
        let (bx, by, bw, bh) = c.bounds();
        if !cv.visible(bx, by + dy, bw, bh) {
            continue;
        }
        let selected = f.sel.contains(&e.rel);
        let hover = f.fx.get(Hit::Entry(c.idx as u32));
        let cut = any_cut && is_cut(f, e);
        let dropping = drop.as_deref() == Some(e.rel.as_str());
        match c.kind {
            Kind::Folder => {
                let r = (bx, by + dy, bw, bh);
                if selected {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, 10.0, selected_fill());
                } else {
                    widgets::highlight(cv, r, 10.0, 0.07, hover);
                }
                if dropping {
                    drop_ring(cv, r, 10.0);
                }
                let g = f.gallery.folder_glyph;
                draw_icon(cv, entry_icon(e), x + w / 2.0, y + 6.0 + (h - 6.0) / 2.0, g, if cut { muted } else { accent });
            }
            Kind::Media => {
                let radius = if narrow { 4.0 } else { 8.0 };
                let pm = f.thumbs.as_mut().and_then(|t| t.get(&e.rel, w as u32, h as u32));
                match pm {
                    Some(pm) => {
                        blend_pixmap_px(cv, pm.as_ref().as_ref(), 0, 0, pm.width(), pm.height(), x as i32, y as i32);
                        if cut {
                            fill_rrect(cv, x, y, w, h, radius, with_alpha(th.color("palette.panel"), 0.5));
                        }
                    }
                    None => {
                        fill_rrect(cv, x, y, w, h, radius, th.color("control.field"));
                        let ic = if e.class == Class::Video { "ui/video" } else { "ui/image" };
                        draw_icon(cv, ic, x + w / 2.0, y + h / 2.0, (h * 0.28).min(40.0), th.color("palette.faint"));
                        let failed = f.thumbs.as_ref().is_some_and(|t| t.failed(&e.rel, e.modified));
                        if !failed {
                            if let Some(path) = model::abs(&f.home, &e.rel) {
                                let src = if e.class == Class::Video { Source::Video } else { Source::Image };
                                want.push(Req { rel: e.rel.clone(), path, len: e.size, mtime: e.modified, w: w as u32, h: h as u32, src, round: radius });
                            }
                        }
                    }
                }
                if e.class == Class::Video {
                    let (cx, cy) = (x + w - 18.0, y + h - 18.0);
                    lite_ui::canvas::fill_circle(cv, cx, cy, 12.0, rgba(0, 0, 0, 0.55));
                    icons::play(cv, cx + 1.0, cy, 12.0, rgba(255, 255, 255, 1.0));
                }
                if hover > 0.05 && !selected {
                    // The name rides the picture's bottom edge under the pointer.
                    let a = hover * 0.59;
                    fill_rrect(cv, x, y + h - 30.0, w, 30.0, radius, rgba(0, 0, 0, a));
                    let right = if e.class == Class::Video { 40.0 } else { 10.0 };
                    f.text.draw_fit(cv, &e.name, x + 10.0, y + h - 11.0, 12.0, Weight::Medium, rgba(255, 255, 255, hover), w - 10.0 - right);
                }
                if selected {
                    let (o, wd) = if narrow { (0.0, 3.0) } else { (4.0, 2.0) };
                    fill_ring(cv, (x - o, y - o, w + 2.0 * o, h + 2.0 * o, radius + o), (x - o + wd, y - o + wd, w + 2.0 * o - 2.0 * wd, h + 2.0 * o - 2.0 * wd, (radius + o - wd).max(0.0)), accent);
                }
                if dropping {
                    drop_ring(cv, (x, y, w, h), radius);
                }
            }
            Kind::Page => {
                let ar = gallery::aspect_of(e);
                let room = (h - 8.0).max(1.0);
                let sw = (w - 8.0).min((room * ar).round());
                let sh = (sw / ar).round();
                let (sx, sy) = ((x + (w - sw) / 2.0).round(), (y + (h - sh) / 2.0).round());
                // The sheet and its shadow are drawn once per size and copied.
                let sheet = page_sheet(&mut f.sheets, sw as u32, sh as u32);
                blend_pixmap_px(cv, sheet.as_ref(), 0, 0, sheet.width(), sheet.height(), sx as i32 - SHEET_PAD as i32, sy as i32 - SHEET_PAD as i32);
                let pdf = e.class == Class::Pdf;
                let pm = if pdf { f.thumbs.as_mut().and_then(|t| t.get(&e.rel, sw as u32, sh as u32)) } else { None };
                match pm {
                    Some(pm) => blend_pixmap_px(cv, pm.as_ref().as_ref(), 0, 0, pm.width(), pm.height(), sx as i32, sy as i32),
                    None => {
                        draw_icon(cv, entry_icon(e), sx + sw / 2.0, sy + sh / 2.0 - 6.0, (sw * 0.32).min(40.0), rgba(120, 120, 120, 1.0));
                        if !e.ext.is_empty() {
                            let ext = e.ext.to_uppercase();
                            f.text.draw_center(cv, &ext, sx + sw / 2.0, sy + sh / 2.0 + sw * 0.2 + 6.0, 10.0, Weight::Mono, rgba(120, 120, 120, 1.0));
                        }
                        if pdf && !f.thumbs.as_ref().is_some_and(|t| t.failed(&e.rel, e.modified)) {
                            if let Some(path) = model::abs(&f.home, &e.rel) {
                                want.push(Req { rel: e.rel.clone(), path, len: e.size, mtime: e.modified, w: sw as u32, h: sh as u32, src: Source::Pdf, round: 0.0 });
                            }
                        }
                    }
                }
                if selected {
                    fill_ring(cv, (sx - 4.0, sy - 4.0, sw + 8.0, sh + 8.0, 6.0), (sx - 2.0, sy - 2.0, sw + 4.0, sh + 4.0, 4.0), accent);
                }
                if cut {
                    fill_rect(cv, sx, sy, sw, sh, with_alpha(th.color("palette.panel"), 0.5));
                }
                if dropping {
                    drop_ring(cv, (x, y, w, h), 6.0);
                }
            }
            Kind::Glyph => {
                if !selected {
                    widgets::highlight(cv, (x, y, w, h), 10.0, 0.06, hover);
                }
                let g = f.gallery.glyph;
                draw_icon(cv, entry_icon(e), x + w / 2.0, y + h / 2.0, g, if selected { accent } else if cut { th.color("palette.faint") } else { muted });
            }
        }
        // The name under a folder or a captioned item: two lines, centered.
        if c.kind == Kind::Folder || c.caption {
            let size = if narrow { 12.0 } else { 12.5 };
            let top = y + h + if c.kind == Kind::Folder { 4.0 } else { gallery::NAME_GAP };
            let maxw = w - 12.0;
            f.text.wrap(&e.name, size, Weight::Medium, maxw, &mut lines);
            let n = lines.len();
            for (li, &(a, b)) in lines.iter().take(2).enumerate() {
                let mut s = e.name[a..b].trim_end().to_string();
                if li == 1 && n > 2 {
                    s = f.text.fit(&e.name[a..], size, Weight::Medium, maxw);
                }
                let lw = f.text.width(&s, size, Weight::Medium);
                let ly = top + 1.0 + li as f32 * 16.0;
                let lx = (x + (w - lw) / 2.0).round();
                if selected {
                    fill_rrect(cv, lx - 6.0, ly, lw + 12.0, 16.0, 6.0, accent);
                }
                let color = if selected { th.color("palette.on_accent") } else if cut { th.color("palette.faint") } else { fg };
                f.text.draw(cv, &s, lx, (ly + 12.0).round(), size, Weight::Medium, color);
            }
        }
    }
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
    let (icon, title, text): (IconFn, String, String) = if f.searching {
        (icons::search, t("plugin.files.empty.noResults").into(), lite_ui::i18n::tf("plugin.files.empty.noMatch", &[("query", &q)]))
    } else if model::is_trash(&f.cwd) {
        (icons::trash, t("plugin.files.empty.trash").into(), String::new())
    } else if f.cwd == RECENT {
        (icons::history, t("plugin.files.empty.recent").into(), t("plugin.files.empty.recentHint").into())
    } else if f.filter != TypeFilter::All && !f.entries.is_empty() {
        (ic_folder_open, t("plugin.files.empty.filter").into(), String::new())
    } else {
        (ic_folder_open, t("plugin.files.empty.folder").into(), String::new())
    };
    let w = body.2.min(360.0);
    let h = f.empty.layout(&f.text, &text, w);
    let r = (body.0 + (body.2 - w) / 2.0, body.1 + ((body.3 - h) / 2.0 - 20.0).max(16.0), w, h);
    f.empty.paint(cv, &mut f.text, r, icon, &title, &text);
}

pub fn status_text(f: &Files) -> (String, String) {
    let n = f.order.len();
    let count = lite_ui::i18n::tp("plugin.files.status.items", n as i64, &[]);
    let sel = f.sel.len();
    let left = if sel > 0 { lite_ui::i18n::tf("plugin.files.status.countSelected", &[("count", &count), ("selected", &sel.to_string())]) } else { count };
    let bytes: u64 = if sel > 0 { f.entries.iter().filter(|e| !e.dir && f.sel.contains(&e.rel)).map(|e| e.size).sum() } else { 0 };
    (left, if bytes > 0 { model::format_size(bytes) } else { String::new() })
}

fn paint_status(f: &mut Files, cv: &mut Canvas) {
    let th = theme::current();
    let s = f.lay.status;
    if !cv.visible(s.0, s.1, s.2, s.3) {
        return;
    }
    fill_rect(cv, s.0, s.1, s.2, 1.0, th.color("control.separator"));
    let (left, right) = status_text(f);
    let muted = th.color("palette.muted");
    let y = baseline(s, 12.0);
    let left_up: String = left.chars().flat_map(char::to_uppercase).collect();
    let rw = if right.is_empty() { 0.0 } else { f.text.width(&right, 11.0, Weight::Mono) + 16.0 };
    f.text.draw_fit(cv, &left_up, s.0 + 16.0, y, 11.0, Weight::Mono, muted, s.2 - 32.0 - rw);
    if !right.is_empty() {
        f.text.draw_right(cv, &right, s.0 + s.2 - 16.0, y, 11.0, Weight::Mono, muted);
    }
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

pub fn paint_dialogs(f: &mut Files, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Req>) {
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
                paint_look(f, cv, i, &mut local, want, top);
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

/// Where the quick look puts its content in a window `w` x `h`.
pub fn look_area(w: f32, h: f32) -> R {
    (56.0, 52.0, (w - 112.0).max(40.0), (h - 52.0 - 76.0).max(40.0))
}

fn paint_look(f: &mut Files, cv: &mut Canvas, i: usize, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Req>, top: bool) {
    let (w, h) = (f.w, f.h);
    let full = (0.0, 0.0, w, h);
    fill_rect(cv, 0.0, 0.0, w, h, rgba(12, 12, 14, 0.91));
    hits.push((full, Hit::Modal));
    let Dialog::Look(look) = &mut f.dialogs[i] else { return };
    let Some(e) = f.entries.get(look.idx) else { return };
    let area = look_area(w, h);
    let white = rgba(255, 255, 255, 1.0);
    let dim = rgba(255, 255, 255, 0.67);
    let fx = &f.fx;
    let hv = |d: DHit| if top { fx.get(Hit::Dlg(d)) } else { 0.0 };
    match &mut look.body {
        LookBody::Image(pm) => {
            let (pw, ph) = (pm.width() as f32, pm.height() as f32);
            let (x, y) = ((area.0 + (area.2 - pw) / 2.0).round(), (area.1 + (area.3 - ph) / 2.0).round());
            blend_pixmap_px(cv, pm.as_ref().as_ref(), 0, 0, pm.width(), pm.height(), x as i32, y as i32);
        }
        LookBody::Loading => {
            let pm = look_pixmap(f.thumbs.as_mut(), e, look.want);
            match pm {
                Some(pm) => {
                    let (pw, ph) = (pm.width() as f32, pm.height() as f32);
                    let (x, y) = ((area.0 + (area.2 - pw) / 2.0).round(), (area.1 + (area.3 - ph) / 2.0).round());
                    blend_pixmap_px(cv, pm.as_ref().as_ref(), 0, 0, pm.width(), pm.height(), x as i32, y as i32);
                    look.body = LookBody::Image(pm);
                }
                None => {
                    f.text.draw_center(cv, t("plugin.files.preview.loading"), area.0 + area.2 / 2.0, area.1 + area.3 / 2.0, 13.0, Weight::Regular, dim);
                    if e.class == Class::Image || e.class == Class::Video || e.class == Class::Pdf {
                        if let Some(path) = model::abs(&f.home, &e.rel) {
                            let src = match e.class {
                                Class::Video => Source::Video,
                                Class::Pdf => Source::Pdf,
                                _ => Source::Image,
                            };
                            want.push(Req { rel: e.rel.clone(), path, len: e.size, mtime: e.modified, w: look.want.0, h: look.want.1, src, round: 0.0 });
                        }
                    }
                }
            }
        }
        LookBody::Text(lines) => {
            let card = area;
            fill_rrect(cv, card.0, card.1, card.2, card.3, 10.0, rgba(250, 250, 248, 1.0));
            clipped(cv, (card.0 + 16.0, card.1 + 14.0, card.2 - 32.0, card.3 - 28.0), |cv| {
                let mut y = card.1 + 30.0;
                for l in lines.iter() {
                    if y > card.1 + card.3 {
                        break;
                    }
                    f.text.draw_fit(cv, l, card.0 + 18.0, y, 12.0, Weight::Mono, rgba(40, 40, 44, 1.0), card.2 - 36.0);
                    y += 17.0;
                }
            });
        }
        LookBody::Archive { data, dir, rows, scroll } => {
            let card = area;
            let th = theme::current();
            widgets::card(cv, card, th.num("style.radius"), th.color("palette.panel"));
            let fg = th.color("palette.text");
            let muted = th.color("palette.muted");
            let bar = (card.0 + 10.0, card.1 + 8.0, card.2 - 20.0, 36.0);
            let up = (bar.0, bar.1 + 1.0, 34.0, 34.0);
            if !dir.is_empty() {
                hits.push((up, Hit::Dlg(DHit::ArchUp)));
            }
            tool_button(cv, up.0 + 17.0, up.1 + 17.0, 32.0, icons::arrow_up, if dir.is_empty() { th.color("palette.faint") } else { muted }, hv(DHit::ArchUp));
            let ex = (bar.0 + bar.2 - 34.0, bar.1 + 1.0, 34.0, 34.0);
            hits.push((ex, Hit::Dlg(DHit::ArchExtract)));
            tool_button(cv, ex.0 + 17.0, ex.1 + 17.0, 32.0, icons::archive, muted, hv(DHit::ArchExtract));
            let where_ = if dir.is_empty() { e.name.clone() } else { format!("{} / {}", e.name, dir.split('/').collect::<Vec<_>>().join(" / ")) };
            f.text.draw_fit(cv, &where_, bar.0 + 44.0, baseline(bar, 13.5), 13.5, Weight::Medium, fg, bar.2 - 92.0);
            fill_rect(cv, card.0, bar.1 + bar.3 + 6.0, card.2, 1.0, th.color("control.separator"));
            let list = (card.0 + 8.0, bar.1 + bar.3 + 10.0, card.2 - 16.0, card.3 - bar.3 - 52.0);
            match data {
                None => {
                    f.text.draw_center(cv, t("plugin.files.preview.loading"), list.0 + list.2 / 2.0, list.1 + 40.0, 13.0, Weight::Regular, muted);
                }
                Some(v) if rows.is_empty() => {
                    let _ = v;
                    f.text.draw_center(cv, t("plugin.files.archive.empty"), list.0 + list.2 / 2.0, list.1 + 40.0, 13.0, Weight::Regular, muted);
                }
                Some(_) => {
                    *scroll = scroll.clamp(0.0, (rows.len() as f32 * 32.0 - list.3).max(0.0));
                    let off = *scroll;
                    let mut ran = false;
                    clipped(cv, list, |cv| {
                        ran = true;
                        for (k, (name, is_dir, size)) in rows.iter().enumerate() {
                            let r = (list.0, list.1 + k as f32 * 32.0 - off, list.2, 32.0);
                            if r.1 + r.3 < list.1 || r.1 > list.1 + list.3 {
                                continue;
                            }
                            if *is_dir {
                                hits.push((r, Hit::Dlg(DHit::ArchRow(k as u16))));
                                row_hover(cv, r, hv(DHit::ArchRow(k as u16)));
                            }
                            let ic = if *is_dir { "ui/folder" } else { "ui/file" };
                            draw_icon(cv, ic, r.0 + 18.0, r.1 + 16.0, 16.0, if *is_dir { th.color("palette.accent") } else { muted });
                            f.text.draw_fit(cv, name, r.0 + 36.0, baseline(r, 13.0), 13.0, Weight::Regular, fg, r.2 - 130.0);
                            if !*is_dir {
                                f.text.draw_right(cv, &model::format_size(*size), r.0 + r.2 - 10.0, baseline(r, 12.0), 12.0, Weight::Regular, muted);
                            }
                        }
                    });
                    if !ran {
                        lite_ui::geom::keep_hits(hits, &f.prev_hits, list);
                    }
                }
            }
            if let Some(v) = data {
                let total = v["total_entries"].as_u64().unwrap_or(0);
                let mut s = format!(
                    "{} · {}",
                    lite_ui::i18n::tp("plugin.files.status.items", total as i64, &[]),
                    lite_ui::i18n::tf("plugin.files.archive.unpacked", &[("size", &model::format_size(v["total_size"].as_u64().unwrap_or(0)))])
                );
                if v["truncated"].as_bool() == Some(true) {
                    s.push_str(" · ");
                    s.push_str(t("plugin.files.archive.truncated"));
                }
                f.text.draw_fit(cv, &s, card.0 + 18.0, card.1 + card.3 - 14.0, 12.0, Weight::Regular, muted, card.2 - 36.0);
            }
        }
        LookBody::None => {
            let (cx, cy) = (area.0 + area.2 / 2.0, area.1 + area.3 / 2.0);
            draw_icon(cv, entry_icon(e), cx, cy - 20.0, 72.0, dim);
            f.text.draw_center(cv, t("plugin.files.preview.none"), cx, cy + 40.0, 13.5, Weight::Medium, dim);
        }
    }
    // The details under it.
    let what = if e.dir { t("plugin.files.status.folder").to_string() } else { model::format_size(e.size) };
    let loc = if model::parent_of(&e.rel).is_empty() { f.home_label().to_string() } else { model::parent_of(&e.rel) };
    let meta = format!("{loc} · {what} · {}", crate::ops::when_label(e.modified, gallery::today()));
    let files = f.order.iter().filter(|&&k| !f.entries[k].dir).count();
    let note = lite_ui::i18n::tp("plugin.files.preview.navHint", files.max(1) as i64, &[]);
    let nw = f.text.width(&note, 12.0, Weight::Regular);
    f.text.draw_fit(cv, &e.name, 24.0, h - 44.0, 15.0, Weight::Medium, white, w - 72.0 - nw);
    f.text.draw_fit(cv, &meta, 24.0, h - 22.0, 12.0, Weight::Regular, dim, w - 72.0 - nw);
    f.text.draw_right(cv, &note, w - 24.0, h - 22.0, 12.0, Weight::Regular, dim);
    // Arrows and close.
    let close = (w - 48.0, 10.0, 36.0, 36.0);
    hits.push((close, Hit::Dlg(DHit::LookClose)));
    widgets::highlight(cv, close, 18.0, 0.18, hv(DHit::LookClose));
    icons::close(cv, close.0 + 18.0, close.1 + 18.0, 20.0, white);
    if files > 1 {
        for (d, r, ic) in [(DHit::LookPrev, (8.0, h / 2.0 - 22.0, 40.0, 44.0), icons::chevron_left as IconFn), (DHit::LookNext, (w - 48.0, h / 2.0 - 22.0, 40.0, 44.0), icons::chevron_right)] {
            hits.push((r, Hit::Dlg(d)));
            widgets::highlight(cv, r, 12.0, 0.18, hv(d));
            ic(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 24.0, white);
        }
    }
}

/// The quick look's picture, once made.
fn look_pixmap(th: Option<&mut crate::thumbs::Thumbs>, e: &Entry, want: (u32, u32)) -> Option<std::rc::Rc<lite_ui::tiny_skia::Pixmap>> {
    th?.get(&e.rel, want.0, want.1)
}

/// Places a Properties modal for its rows.
pub fn place_props(text: &Text, win: (f32, f32), p: &mut crate::Props) {
    let bw = Modal::body_width(win.0, false);
    let h = p.kv.layout(text, p.rows.iter().map(|(k, v)| (k.as_str(), v.as_str())), bw, 0.0);
    p.modal = Modal::place(win, false, h);
}
