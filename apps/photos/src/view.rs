//! Layout and painting of the library window. Painting reads the layout made
//! in `layout` and `Photos::layout_grid` and draws only what is in view: the
//! grid paints the rows of the scrolled range (a binary search finds the
//! first), and the thumbnails missing from that range are asked for once.

use lite_ui::button::{tool_button, IconButton};
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect};
use lite_ui::compact::{is_compact, Action};
use lite_ui::data::{nav_icon, nav_row, NAV_ICON, NAV_ICON_X};
use lite_ui::feedback::{self, Tone};
use lite_ui::field::{self, SEARCH_H};
use lite_ui::icons::{self, IconFn};
use lite_ui::imageview::{paint_scaled, Quality};
use lite_ui::overlay::Modal;
use lite_ui::tiny_skia::Color;
use lite_ui::{i18n, icon, rgba, theme, widgets, Canvas, Text, Weight, R};

use crate::model::{self, Level};
use crate::thumbs::Req;
use crate::{t, Act, BarId, DHit, Dialog, Hit, Kind, Photos, Settings, BAR, HEAD, PAD, RAIL_ICONS, RAIL_OPEN, SECTIONS};

pub const PICK_ROW: f32 = 48.0;
const SECTION_H: f32 = 36.0;
const PLACE_ROW: f32 = 64.0;
const ALBUM_MIN: f32 = 150.0;
const FOLDER_ROW: f32 = 44.0;

macro_rules! glyphs {
    ($($f:ident => $name:literal,)*) => {
        $(pub fn $f(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
            icon::draw(cv, $name, cx, cy, s, c);
        })*
    };
}

glyphs! {
    ic_image => "ui/image",
    ic_star => "ui/star",
    ic_video => "ui/video",
    ic_trash => "ui/trash",
    ic_layers => "ui/layers",
    ic_search => "ui/search",
    ic_pin => "ui/pin",
    ic_folder_plus => "ui/folder-plus",
}

pub fn baseline(r: R, size: f32) -> f32 {
    (r.1 + r.3 / 2.0 + size * 0.36).round()
}

pub fn with_alpha(c: Color, a: f32) -> Color {
    rgba((c.red() * 255.0) as u8, (c.green() * 255.0) as u8, (c.blue() * 255.0) as u8, a)
}

// ---------- the bars' actions ----------

fn ic(a: Act) -> Action<'static, Act> {
    let act = Action::icon(a, icons::more, a.label());
    if a.danger() {
        act.kind(lite_ui::button::ButtonKind::Danger)
    } else {
        act
    }
}

pub fn top_actions(p: &Photos) -> Vec<Action<'static, Act>> {
    let grid = p.view.is_grid() && p.view_level().is_some();
    vec![
        ic(Act::ZoomOut).disabled(!grid || p.level == Level::Year),
        ic(Act::ZoomIn).disabled(!grid || p.level == Level::Day),
        ic(Act::Select).active(p.selecting).disabled(!p.view.is_grid()),
        ic(Act::Scan),
        ic(Act::Import),
        ic(Act::Settings),
    ]
}

pub fn head_actions(p: &Photos) -> Vec<Action<'static, Act>> {
    let mut v = Vec::new();
    if p.view.is_grid() && p.view.kind != Kind::Trash && !p.rows.is_empty() {
        v.push(ic(Act::Slideshow));
    }
    match p.view.kind {
        Kind::Album(_) => {
            v.push(ic(Act::RenameAlbum));
            v.push(ic(Act::DeleteAlbum));
        }
        Kind::Albums => v.push(ic(Act::NewAlbum)),
        Kind::Trash if !p.rows.is_empty() => v.push(ic(Act::EmptyTrash)),
        _ => {}
    }
    v
}

pub fn sel_actions(p: &Photos) -> Vec<Action<'static, Act>> {
    let none = p.sel.is_empty();
    let mut v = vec![ic(Act::SelectAll)];
    if p.view.kind == Kind::Trash {
        v.push(ic(Act::Restore).disabled(none));
        v.push(ic(Act::DeleteForever).disabled(none));
    } else {
        v.push(ic(Act::Favorite).disabled(none));
        v.push(ic(Act::AddToAlbum).disabled(none));
        if matches!(p.view.kind, Kind::Album(_)) {
            v.push(ic(Act::RemoveFromAlbum).disabled(none));
        }
        v.push(ic(Act::Export).disabled(none));
        v.push(ic(Act::Trash).disabled(none));
    }
    v.push(ic(Act::Done).keep());
    v
}

// ---------- layout ----------

pub fn layout(p: &mut Photos) {
    let (w, h) = (p.w, p.h);
    if w < 1.0 {
        return;
    }
    let compact = is_compact(w);
    let rail_w = if compact { RAIL_ICONS } else { RAIL_OPEN };
    let l = &mut p.lay;
    l.compact = compact;
    l.bar = (0.0, 0.0, w, BAR);
    l.rail = (0.0, BAR, rail_w, (h - BAR).max(0.0));
    layout_rail(p);
    let l = &mut p.lay;
    // The bar: the search, then the tools at the right.
    let tools_w = 6.0 * 36.0 + 5.0 * 4.0;
    // Between the search and the tools: the tags button.
    let tag_w = lite_ui::pinned::BUTTON + 2.0;
    let search_w = if compact { (w - 16.0 - 2.0 * 40.0 - tag_w).clamp(100.0, 420.0) } else { (w - rail_w - 24.0 - tools_w - tag_w).clamp(160.0, 420.0) };
    // The window controls (lite-ui's chrome) sit at the start of the bar.
    let sx = if compact { lite_ui::chrome::INSET } else { (rail_w + 8.0).max(lite_ui::chrome::INSET) };
    l.search = (sx, ((BAR - SEARCH_H) / 2.0).round(), search_w.min(w - sx - 56.0 - tag_w).max(80.0), SEARCH_H);
    let tag_x = l.search.0 + l.search.2 + 2.0;
    let tx = tag_x + tag_w + 4.0;
    let main_x = rail_w + 1.0;
    l.main = (main_x, BAR, (w - main_x).max(0.0), (h - BAR).max(0.0));
    l.head = (main_x, BAR, l.main.2, HEAD);
    l.back = (main_x + 6.0, BAR + 6.0, 36.0, 36.0);
    l.body = (main_x, BAR + HEAD, l.main.2, (h - BAR - HEAD).max(0.0));
    // Under the title, a line with the tag in use and the pinned ones.
    let active = p.active_tags();
    p.tags.set_active(active);
    p.tags.button = (tag_x, ((BAR - 34.0) / 2.0).round(), lite_ui::pinned::BUTTON, 34.0);
    let row = p.tags.row_h();
    let l = &mut p.lay;
    p.tags.place(&p.text, (l.body.0 + 14.0, l.body.1 + 2.0, if row > 0.0 { l.body.2 - 28.0 } else { 0.0 }, row));
    l.body.1 += row;
    l.body.3 = (l.body.3 - row).max(0.0);
    let acts = top_actions(p);
    p.top_bar.layout(&p.text, &acts, (tx, ((BAR - 36.0) / 2.0).round(), (w - 8.0 - tx).max(0.0), 36.0), compact);
    let head = p.lay.head;
    let left = head.0 + head.2 * 0.4;
    let ha = head_actions(p);
    p.head_bar.layout(&p.text, &ha, (left, head.1 + 6.0, (head.0 + head.2 - 8.0 - left).max(0.0), 36.0), compact);
    let sa = sel_actions(p);
    let left = head.0 + 130.0;
    p.sel_bar.layout(&p.text, &sa, (left, head.1 + 6.0, (head.0 + head.2 - 8.0 - left).max(0.0), 36.0), compact);
    layout_cards(p);
}

/// Album cards or place rows, in content coordinates (from the body's top).
fn layout_cards(p: &mut Photos) {
    let body = p.lay.body;
    let inner = (body.2 - 2.0 * 14.0).max(1.0);
    p.lay.cards.clear();
    match p.view.kind {
        Kind::Albums => {
            let cols = ((inner + 12.0) / (ALBUM_MIN + 12.0)).floor().max(1.0) as usize;
            let cw = ((inner - 12.0 * (cols as f32 - 1.0)) / cols as f32).floor();
            let ch = cw + 46.0;
            let n = p.albums.len() + 1;
            for i in 0..n {
                let (r, c) = (i / cols, i % cols);
                p.lay.cards.push((body.0 + 14.0 + c as f32 * (cw + 12.0), 8.0 + r as f32 * (ch + 16.0), cw, ch));
            }
            let rows = n.div_ceil(cols);
            p.lay.content_h = 8.0 + rows as f32 * (ch + 16.0) + 12.0;
        }
        Kind::Places => {
            for i in 0..p.places.len() {
                p.lay.cards.push((body.0 + 8.0, 6.0 + i as f32 * PLACE_ROW, body.2 - 16.0, PLACE_ROW));
            }
            p.lay.content_h = 12.0 + p.places.len() as f32 * PLACE_ROW;
        }
        _ => p.lay.content_h = 0.0,
    }
}

pub fn place_settings(text: &Text, win: (f32, f32), s: &mut Settings) {
    let bw = Modal::body_width(win.0, true);
    let h = 22.0 + s.folders.len() as f32 * FOLDER_ROW + 8.0 + 36.0 + 16.0 + s.drives_row.layout(text, bw) + 8.0 + s.places_row.layout(text, bw) + 16.0 + 36.0;
    s.modal = Modal::place(win, true, h);
}

// ---------- painting ----------

pub fn paint(p: &mut Photos, cv: &mut Canvas) {
    if p.w < 1.0 {
        return;
    }
    let th = theme::current();
    // The last paint's list stays in `prev_hits` for the parts this one skips.
    let mut hits = std::mem::take(&mut p.prev_hits);
    hits.clear();
    std::mem::swap(&mut p.prev_hits, &mut p.hits);
    let mut want = Vec::new();
    if p.editor.is_some() {
        crate::editor::paint(p, cv, &mut hits);
    } else if p.viewer.is_some() {
        crate::viewer::paint(p, cv, &mut hits);
    } else {
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        paint_bar(p, cv, &mut hits);
        paint_rail(p, cv, &mut hits);
        let r = p.lay.rail;
        fill_rect(cv, r.0 + r.2, r.1, 1.0, r.3, th.color("control.separator"));
        paint_head(p, cv, &mut hits);
        paint_body(p, cv, &mut hits, &mut want);
        p.tags.paint_row(cv, &mut p.text);
        p.tags.paint_button(cv);
    }
    p.modal_from = hits.len();
    paint_dialogs(p, cv, &mut hits);
    if let Some((m, _)) = &p.menu {
        hits.push((m.area(), Hit::Modal));
        m.paint(cv, &mut p.text);
    }
    if let Some((fc, _)) = &mut p.chooser {
        hits.push(((0.0, 0.0, p.w, p.h), Hit::Modal));
        fc.paint(cv, &mut p.text);
    }
    p.tags.paint_menu(cv, &mut p.text);
    p.toast.paint(cv, &mut p.text);
    p.hits = hits;
    ask_thumbs(p, want);
}

/// Asks for the thumbnails missing from the view (once per new set).
fn ask_thumbs(p: &mut Photos, want: Vec<(i64, u32)>) {
    if want.is_empty() || p.thumbs.is_none() {
        return;
    }
    let mut h = lite_ui::icon::Stable::new();
    for (id, s) in &want {
        h = h.num(*id as u64).num(*s as u64);
    }
    let key = h.finish();
    if key == p.wanted {
        return;
    }
    p.wanted = key;
    let ids: Vec<i64> = want.iter().map(|w| w.0).collect();
    p.ensure_sources(&ids);
    let reqs: Vec<Req> = want.iter().filter_map(|(id, cell)| p.sources.get(id).map(|s| Req { id: *id, src: s.clone(), cell: *cell })).collect();
    if let Some(th) = &mut p.thumbs {
        th.want(reqs);
    }
}

fn paint_bar(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let th = theme::current();
    let b = p.lay.bar;
    if !cv.visible(b.0, b.1, b.2, b.3) {
        return lite_ui::geom::keep_hits(hits, &p.prev_hits, b);
    }
    fill_rect(cv, 0.0, BAR - 1.0, p.w, 1.0, th.color("control.separator"));
    let s = p.lay.search;
    hits.push((s, Hit::Search));
    let parts = field::search_bar(cv, &mut p.text, s, &p.search, t("plugin.photos.search.placeholder"), p.fx.get(Hit::Search), p.fx.get(Hit::SearchClear));
    if let Some(c) = parts.clear {
        hits.push((c, Hit::SearchClear));
    }
    let acts = top_actions(p);
    for pl in &p.top_bar.placed {
        hits.push((pl.rect, Hit::Act(BarId::Top, pl.id)));
    }
    if let Some(r) = p.top_bar.more {
        hits.push((r, Hit::More(BarId::Top)));
    }
    let fx = &p.fx;
    p.top_bar.paint_with(cv, &mut p.text, &acts, |a| fx.get(Hit::Act(BarId::Top, a)), fx.get(Hit::More(BarId::Top)), |cv, _, a, x, y, c| {
        icon::draw(cv, a.icon(), x, y, 19.0, c);
        true
    });
}

/// Where the rail's sections stand now, and the scan's progress.
pub fn layout_rail(p: &mut Photos) {
    let rail_w = p.lay.rail.2;
    // The sections scroll over the scan's progress, at the rail's foot while there is one.
    let foot = if p.scan.running || p.naming { 48.0 } else { 0.0 };
    let at = |i: usize| 8.0 + i as f32 * (SECTION_H + 2.0);
    let on = p.view.rail_kind();
    let on = SECTIONS.iter().position(|s| s.0 == on).map(|i| (at(i), at(i) + SECTION_H));
    p.side.place((0.0, BAR, rail_w, (p.lay.rail.3 - foot).max(0.0)), at(SECTIONS.len()) + 6.0, on);
    p.lay.sections.clear();
    p.lay.sections.extend((0..SECTIONS.len()).map(|i| p.side.row(at(i), SECTION_H, 8.0)));
    let h = p.h;
    p.lay.status = if p.lay.compact { (0.0, h - 44.0, rail_w, 44.0) } else { (8.0, h - 44.0, rail_w - 16.0, 36.0) };
}

fn paint_rail(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    layout_rail(p);
    let th = theme::current();
    let r = p.lay.rail;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return lite_ui::geom::keep_hits(hits, &p.prev_hits, r);
    }
    let active = p.view.rail_kind();
    let compact = p.lay.compact;
    hits.extend((0..SECTIONS.len()).filter_map(|i| Some((p.side.seen(p.lay.sections[i])?, Hit::Section(i as u8)))));
    let side = std::mem::take(&mut p.side);
    side.paint(cv, |cv| {
        for (i, (kind, ic, key)) in SECTIONS.iter().enumerate() {
            let r = p.lay.sections[i];
            let on = *kind == active;
            let hover = p.fx.get(Hit::Section(i as u8));
            if compact {
                let c = nav_icon(cv, r, on, hover);
                icon::draw(cv, ic, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, NAV_ICON, c);
            } else {
                let label = p.text.fit(t(key), 13.5, Weight::Medium, r.2 - 46.0);
                let fg = nav_row(cv, &mut p.text, r, &label, "", Tone::Neutral, on, hover);
                icon::draw(cv, ic, r.0 + NAV_ICON_X, r.1 + r.3 / 2.0, 18.0, if on { th.color("palette.accent") } else { fg });
            }
        }
    });
    p.side = side;
    paint_status(p, cv);
}

/// The scan's progress at the rail's foot (a spinner alone when compact).
fn paint_status(p: &mut Photos, cv: &mut Canvas) {
    let r = p.lay.status;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let s = &p.scan;
    let text = if s.running {
        if s.total > 0 && s.phase == "reading" {
            i18n::tf("plugin.photos.scan.progress", &[("done", &s.done.to_string()), ("total", &s.total.to_string())])
        } else {
            t("plugin.photos.scan.listing").to_string()
        }
    } else if p.naming {
        t("plugin.photos.scan.places").to_string()
    } else {
        return;
    };
    let muted = th.color("palette.muted");
    let angle = (s.done as f32) * 0.6;
    if p.lay.compact {
        feedback::spinner(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 16.0, angle, muted);
    } else {
        feedback::spinner(cv, r.0 + 10.0, r.1 + r.3 / 2.0, 14.0, angle, muted);
        p.text.draw_fit(cv, &text, r.0 + 24.0, baseline(r, 12.0), 12.0, Weight::Regular, muted, r.2 - 26.0);
    }
}

fn paint_head(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let th = theme::current();
    let hd = p.lay.head;
    if !cv.visible(hd.0, hd.1, hd.2, hd.3) {
        return lite_ui::geom::keep_hits(hits, &p.prev_hits, hd);
    }
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let fx = &p.fx;
    if p.selecting {
        let n = p.sel.len();
        let label = i18n::tp("plugin.photos.count.selected", n as i64, &[("count", &n.to_string())]);
        p.text.draw_fit(cv, &label, hd.0 + 16.0, baseline(hd, 14.0), 14.0, Weight::Medium, fg, 120.0);
        let acts = sel_actions(p);
        for pl in &p.sel_bar.placed {
            if !acts.iter().any(|a| a.id == pl.id && a.disabled) {
                hits.push((pl.rect, Hit::Act(BarId::Sel, pl.id)));
            }
        }
        if let Some(r) = p.sel_bar.more {
            hits.push((r, Hit::More(BarId::Sel)));
        }
        p.sel_bar.paint_with(cv, &mut p.text, &acts, |a| fx.get(Hit::Act(BarId::Sel, a)), fx.get(Hit::More(BarId::Sel)), |cv, _, a, x, y, c| {
            icon::draw(cv, a.icon(), x, y, 19.0, c);
            true
        });
        return;
    }
    let mut x = hd.0 + 16.0;
    if p.view.prev.is_some() {
        let b = p.lay.back;
        hits.push((b, Hit::Back));
        IconButton::new("ui/arrow-left").size(19.0).color(muted).paint(cv, b, fx.get(Hit::Back));
        x = b.0 + b.2 + 8.0;
    }
    let room = p.head_bar.placed.first().map(|pl| pl.rect.0).or(p.head_bar.more.map(|m| m.0)).unwrap_or(hd.0 + hd.2) - x - 8.0;
    if p.view.is_content() {
        let title = p.title();
        let end = p.text.draw_fit(cv, &title, x, baseline(hd, 15.0), 15.0, Weight::Medium, fg, room - 70.0);
        let n = p.rows.len();
        let sub = i18n::tp("plugin.photos.count.items", n as i64, &[("count", &n.to_string())]);
        p.text.draw_fit(cv, &sub, end + 10.0, baseline(hd, 12.0), 12.0, Weight::Regular, muted, (x + room - end - 10.0).max(0.0));
    } else if p.view.kind == Kind::Albums {
        let n = p.albums.len();
        let sub = i18n::tp("plugin.photos.count.albums", n as i64, &[("count", &n.to_string())]);
        p.text.draw_fit(cv, &sub, x, baseline(hd, 12.5), 12.5, Weight::Regular, muted, room);
    } else if p.view.kind == Kind::Places {
        let n = p.places.len();
        let sub = i18n::tp("plugin.photos.count.places", n as i64, &[("count", &n.to_string())]);
        p.text.draw_fit(cv, &sub, x, baseline(hd, 12.5), 12.5, Weight::Regular, muted, room);
    } else if p.loaded && !p.rows.is_empty() {
        let n = p.rows.len();
        let sub = i18n::tp("plugin.photos.count.items", n as i64, &[("count", &n.to_string())]);
        p.text.draw_fit(cv, &sub, x, baseline(hd, 12.5), 12.5, Weight::Regular, muted, room);
    }
    let acts = head_actions(p);
    for pl in &p.head_bar.placed {
        hits.push((pl.rect, Hit::Act(BarId::Head, pl.id)));
    }
    if let Some(r) = p.head_bar.more {
        hits.push((r, Hit::More(BarId::Head)));
    }
    p.head_bar.paint_with(cv, &mut p.text, &acts, |a| fx.get(Hit::Act(BarId::Head, a)), fx.get(Hit::More(BarId::Head)), |cv, _, a, x, y, c| {
        icon::draw(cv, a.icon(), x, y, 19.0, c);
        true
    });
}

/// Whether a damage `clip` stays inside the body's height (no layer needed:
/// nothing drawn in the body reaches past its sides).
fn within(body: R, clip: R) -> bool {
    clip.1 >= body.1 && clip.1 + clip.3 <= body.1 + body.3 && clip.0 >= body.0
}

fn paint_body(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<(i64, u32)>) {
    let body = p.lay.body;
    if !cv.visible(body.0, body.1, body.2, body.3) {
        return lite_ui::geom::keep_hits(hits, &p.prev_hits, body);
    }
    let direct = within(body, cv.clip());
    let mut draw = |cv: &mut Canvas| match p.view.kind {
        Kind::Albums => paint_albums(p, cv, hits, want),
        Kind::Places => paint_places(p, cv, hits, want),
        _ => paint_grid(p, cv, hits, want),
    };
    if direct {
        draw(cv);
    } else {
        clipped(cv, body, draw);
    }
    p.scroll.paint_bar(cv, body);
}

fn empty_state(p: &Photos) -> (IconFn, &'static str, &'static str, bool) {
    match p.view.kind {
        Kind::Results | Kind::Search => (ic_search, t("plugin.photos.empty.noMatch"), "", false),
        Kind::Favorites => (ic_star, t("plugin.photos.empty.favorites"), t("plugin.photos.empty.favoritesBody"), false),
        Kind::Videos => (ic_video, t("plugin.photos.empty.videos"), "", false),
        Kind::Trash => (ic_trash, t("plugin.photos.empty.trash"), "", false),
        Kind::Album(_) => (ic_layers, t("plugin.photos.empty.album"), t("plugin.photos.empty.albumBody"), false),
        Kind::Places => (ic_pin, t("plugin.photos.empty.places"), t("plugin.photos.empty.placesBody"), false),
        _ if p.scan.running => (ic_image, t("plugin.photos.scan.listing"), "", false),
        _ => (ic_image, t("plugin.photos.empty.title"), t("plugin.photos.empty.body"), true),
    }
}

fn paint_empty(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let body = p.lay.body;
    let (icon_fn, title, text, action) = empty_state(p);
    let w = body.2.min(420.0);
    let h = p.empty.layout(&p.text, text, w);
    let r = (body.0 + (body.2 - w) / 2.0, body.1 + 56.0, w, h);
    p.empty.paint(cv, &mut p.text, r, icon_fn, title, text);
    if action {
        let label = t("plugin.photos.settings.addFolder");
        let b = lite_ui::button::Button::new(label, lite_ui::button::ButtonKind::Secondary).icon(ic_folder_plus).size(13.0);
        let bw = b.width(&p.text);
        let br = ((body.0 + (body.2 - bw) / 2.0).round(), r.1 + h + 14.0, bw, 32.0);
        hits.push((br, Hit::EmptyAction));
        b.paint(cv, &mut p.text, br, p.fx.get(Hit::EmptyAction));
    }
}

fn paint_grid(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<(i64, u32)>) {
    let body = p.lay.body;
    if p.loaded && p.rows.is_empty() {
        return paint_empty(p, cv, hits);
    }
    let th = theme::current();
    let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
    let cell_bg = with_alpha(fg, 0.06);
    let off = p.scroll.offset();
    let (x0, y0) = (body.0 + PAD, body.1 + PAD - off);
    let clip = cv.clip();
    let (top, bottom) = (clip.1.max(body.1) - y0, (clip.1 + clip.3).min(body.1 + body.3) - y0);
    let cell = p.grid.cell;
    let cs = cell.round() as u32;
    let gap = p.grid.gap;
    let white = rgba(255, 255, 255, 1.0);
    let from = model::first_row_at(&p.grid.rows, top);
    let rows: Vec<model::GridRow> = p.grid.rows[from..].iter().take_while(|r| r.top < bottom).copied().collect();
    // Hits for the rows in view only (the click needs nothing else).
    let view_top = off - PAD;
    let view_bottom = off + body.3;
    for row in &rows {
        let y = y0 + row.top;
        if row.header {
            let g = p.groups[row.group];
            let ts = p.rows[row.start].taken_ts;
            let mut label = model::group_label(g.key, ts);
            if let Some(c) = label.chars().next() {
                let up: String = c.to_uppercase().collect();
                label.replace_range(..c.len_utf8(), &up);
            }
            let hy = y + 10.0;
            let end = p.text.draw_fit(cv, &label, x0 + 2.0, (hy + 17.0 + 5.0).round(), 14.0, Weight::Medium, fg, body.2 - 120.0);
            p.text.draw(cv, &(g.end - g.start).to_string(), end + 8.0, (hy + 17.0 + 4.0).round(), 11.0, Weight::Mono, muted);
            let pick = (body.0 + body.2 - PAD - 36.0, hy, 34.0, 34.0);
            let h = Hit::Group(row.group as u32);
            let hv = p.fx.get(h);
            if p.selecting || hv > 0.0 || p.fx.current().is_some_and(|c| c == Hit::Group(row.group as u32)) {
                tool_button(cv, pick.0 + 17.0, pick.1 + 17.0, 30.0, icons::check, muted, hv);
            }
            if row.top + row.height > view_top && row.top < view_bottom {
                hits.push(((body.0, y, body.2, row.height), h));
            }
            continue;
        }
        for i in row.start..row.end {
            let r = &p.rows[i];
            let col = (i - row.start) as f32;
            let x = (x0 + col * (cell + gap)).round();
            let yy = y.round();
            if row.top + row.height > view_top && row.top < view_bottom {
                hits.push(((x, yy, cell, cell), Hit::Cell(i as u32)));
            }
            if !cv.visible(x, yy, cell, cell) {
                continue;
            }
            let selected = p.selecting && p.sel.contains(&r.id);
            let pm = p.thumbs.as_mut().and_then(|t| t.get(r.id, cs));
            match pm {
                Some(pm) if selected => {
                    let s = (cell * 0.88).round();
                    fill_rrect(cv, x, yy, cell, cell, 3.0, cell_bg);
                    paint_scaled(cv, pm.as_ref().as_ref(), (x + (cell - s) / 2.0, yy + (cell - s) / 2.0, s, s), (x, yy, cell, cell), Quality::Best);
                }
                Some(pm) => {
                    lite_ui::canvas::blend_pixmap_px(cv, pm.as_ref().as_ref(), 0, 0, pm.width(), pm.height(), x as i32, yy as i32);
                }
                None => {
                    fill_rrect(cv, x, yy, cell, cell, 3.0, cell_bg);
                    let failed = p.thumbs.as_ref().is_some_and(|t| t.failed(r.id));
                    if failed {
                        icon::draw(cv, if r.video { "ui/video" } else { "ui/image" }, x + cell / 2.0, yy + cell / 2.0, 22.0, muted);
                    } else {
                        want.push((r.id, cs));
                    }
                }
            }
            if r.video {
                let dur = if r.seconds > 0 { model::format_duration(r.seconds) } else { String::new() };
                let tw = if dur.is_empty() { 0.0 } else { p.text.width(&dur, 10.5, Weight::Mono) + 3.0 };
                let bw = 22.0 + tw;
                let br = (x + cell - 4.0 - bw, yy + cell - 4.0 - 18.0, bw, 18.0);
                fill_rrect(cv, br.0, br.1, br.2, br.3, 9.0, rgba(0, 0, 0, 0.45));
                icons::play(cv, br.0 + 11.0, br.1 + 9.0, 10.0, white);
                if !dur.is_empty() {
                    p.text.draw(cv, &dur, br.0 + 18.0, br.1 + 13.0, 10.5, Weight::Mono, white);
                }
            }
            if r.favorite {
                let (cx, cy) = (x + 4.0 + 10.0, yy + cell - 4.0 - 10.0);
                fill_circle(cv, cx, cy, 10.0, rgba(0, 0, 0, 0.45));
                icon::draw(cv, "ui/star", cx, cy, 13.0, white);
            }
            if p.selecting {
                let (cx, cy) = (x + 5.0 + 11.0, yy + 5.0 + 11.0);
                if selected {
                    fill_circle(cv, cx, cy, 11.0, accent);
                    icons::check(cv, cx, cy, 14.0, white);
                } else {
                    fill_circle(cv, cx, cy, 11.0, white);
                    fill_circle(cv, cx, cy, 9.0, rgba(0, 0, 0, 0.25));
                }
            }
        }
    }
}

fn paint_albums(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<(i64, u32)>) {
    let th = theme::current();
    let body = p.lay.body;
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let cell_bg = with_alpha(fg, 0.06);
    let off = p.scroll.offset();
    let radius = th.num("style.radius").clamp(6.0, 10.0);
    for (i, r0) in p.lay.cards.clone().into_iter().enumerate() {
        let r = (r0.0, body.1 + r0.1 - off, r0.2, r0.3);
        if r.1 + r.3 < body.1 || r.1 > body.1 + body.3 {
            continue;
        }
        let cover = (r.0, r.1, r.2, r.2);
        let new = i == p.albums.len();
        let h = if new { Hit::NewAlbumCard } else { Hit::Album(i as u32) };
        hits.push((r, h));
        let lift = (p.fx.get(h) * 2.0).round();
        let cover = (cover.0, cover.1 - lift, cover.2, cover.3);
        if new {
            fill_rrect(cv, cover.0, cover.1, cover.2, cover.3, radius, with_alpha(fg, 0.18));
            fill_rrect(cv, cover.0 + 1.0, cover.1 + 1.0, cover.2 - 2.0, cover.3 - 2.0, radius - 1.0, th.color("palette.panel"));
            icon::draw(cv, "ui/plus", cover.0 + cover.2 / 2.0, cover.1 + cover.3 / 2.0, 26.0, muted);
            p.text.draw_fit(cv, t("plugin.photos.album.new"), r.0, r.1 + r.2 + 20.0, 13.5, Weight::Medium, fg, r.2);
            continue;
        }
        let a = p.albums[i].clone();
        let cs = cover.2.round() as u32;
        let pm = a.cover.and_then(|c| p.thumbs.as_mut().and_then(|t| t.get(c, cs)));
        match pm {
            Some(pm) => {
                let mut pmc = (*pm).clone();
                lite_ui::canvas::round_corners(&mut pmc, radius);
                lite_ui::canvas::blend_pixmap_px(cv, pmc.as_ref(), 0, 0, pmc.width(), pmc.height(), cover.0 as i32, cover.1 as i32);
            }
            None => {
                fill_rrect(cv, cover.0, cover.1, cover.2, cover.3, radius, cell_bg);
                icon::draw(cv, "ui/layers", cover.0 + cover.2 / 2.0, cover.1 + cover.3 / 2.0, 26.0, muted);
                if let Some(c) = a.cover {
                    if !p.thumbs.as_ref().is_some_and(|t| t.failed(c)) {
                        want.push((c, cs));
                    }
                }
            }
        }
        p.text.draw_fit(cv, &a.name, r.0, r.1 + r.2 + 20.0, 13.5, Weight::Medium, fg, r.2);
        let count = i18n::tp("plugin.photos.count.items", a.count, &[("count", &a.count.to_string())]);
        p.text.draw_fit(cv, &count, r.0, r.1 + r.2 + 38.0, 12.0, Weight::Regular, muted, r.2);
    }
}

fn paint_places(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<(i64, u32)>) {
    if p.places.is_empty() {
        return paint_empty(p, cv, hits);
    }
    let th = theme::current();
    let body = p.lay.body;
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let off = p.scroll.offset();
    for (i, r0) in p.lay.cards.clone().into_iter().enumerate() {
        let r = (r0.0, body.1 + r0.1 - off, r0.2, r0.3);
        if r.1 + r.3 < body.1 || r.1 > body.1 + body.3 {
            continue;
        }
        let h = Hit::Place(i as u32);
        hits.push((r, h));
        widgets::highlight(cv, (r.0, r.1 + 2.0, r.2, r.3 - 4.0), 8.0, 0.07, p.fx.get(h));
        let pl = p.places[i].clone();
        let (tx, ty) = (r.0 + 8.0, r.1 + 8.0);
        let pm = pl.cover.and_then(|c| p.thumbs.as_mut().and_then(|t| t.get(c, 48)));
        match pm {
            Some(pm) => {
                let mut pmc = (*pm).clone();
                lite_ui::canvas::round_corners(&mut pmc, 6.0);
                lite_ui::canvas::blend_pixmap_px(cv, pmc.as_ref(), 0, 0, 48, 48, tx as i32, ty as i32);
            }
            None => {
                fill_rrect(cv, tx, ty, 48.0, 48.0, 6.0, with_alpha(fg, 0.06));
                icon::draw(cv, "ui/pin", tx + 24.0, ty + 24.0, 18.0, muted);
                if let Some(c) = pl.cover {
                    want.push((c, 48));
                }
            }
        }
        let name = if pl.name.is_empty() { t("plugin.photos.places.unnamed").to_string() } else { pl.name.clone() };
        p.text.draw_fit(cv, &name, tx + 60.0, r.1 + 28.0, 13.5, Weight::Medium, fg, r.2 - 80.0);
        let count = i18n::tp("plugin.photos.count.items", pl.count, &[("count", &pl.count.to_string())]);
        p.text.draw_fit(cv, &count, tx + 60.0, r.1 + 46.0, 12.0, Weight::Regular, muted, r.2 - 80.0);
    }
}

// ---------- dialogs ----------

fn paint_dialogs(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let win = (p.w, p.h);
    let fx = &p.fx;
    let hv = |h| fx.get(Hit::Dlg(h));
    match &p.dialog {
        Some(Dialog::Confirm(c, _)) => {
            hits.push(((0.0, 0.0, win.0, win.1), Hit::Modal));
            c.paint(cv, &mut p.text, (0.0, 0.0, win.0, win.1), [hv(DHit::Cancel), hv(DHit::Ok)]);
            hits.push((c.cancel_r, Hit::Dlg(DHit::Cancel)));
            hits.push((c.ok_r, Hit::Dlg(DHit::Ok)));
        }
        Some(Dialog::Prompt(pr, _)) => {
            hits.push(((0.0, 0.0, win.0, win.1), Hit::Modal));
            pr.paint(cv, &mut p.text, (0.0, 0.0, win.0, win.1), [hv(DHit::Cancel), hv(DHit::Ok)]);
            hits.push((pr.cancel_r, Hit::Dlg(DHit::Cancel)));
            hits.push((pr.ok_r, Hit::Dlg(DHit::Ok)));
        }
        Some(Dialog::Settings(s)) => {
            hits.push(((0.0, 0.0, win.0, win.1), Hit::Modal));
            paint_settings(&mut p.text, cv, hits, &p.prev_hits, s, win, &hv);
        }
        Some(Dialog::Pick(pk)) => {
            hits.push(((0.0, 0.0, win.0, win.1), Hit::Modal));
            let th = theme::current();
            let m = pk.modal;
            m.paint(cv, &mut p.text, win, t("plugin.photos.action.addToAlbum"), hv(DHit::Close));
            hits.push((m.close, Hit::Dlg(DHit::Close)));
            let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
            let albums = &p.albums;
            let text = &mut p.text;
            let mut ran = false;
            clipped(cv, m.body, |cv| {
                ran = true;
                for i in 0..=albums.len() {
                    let r = (m.body.0 - 6.0, m.body.1 + i as f32 * PICK_ROW, m.body.2 + 12.0, PICK_ROW - 2.0);
                    if r.1 > m.body.1 + m.body.3 {
                        break;
                    }
                    let h = if i == albums.len() { DHit::PickNew } else { DHit::Pick(i as u16) };
                    hits.push((r, Hit::Dlg(h)));
                    widgets::highlight(cv, r, 8.0, 0.07, hv(h));
                    let (label, count, ic) = if i == albums.len() {
                        (t("plugin.photos.album.new").to_string(), String::new(), "ui/plus")
                    } else {
                        let a = &albums[i];
                        (a.name.clone(), i18n::tp("plugin.photos.count.items", a.count, &[("count", &a.count.to_string())]), "ui/layers")
                    };
                    fill_rrect(cv, r.0 + 8.0, r.1 + 7.0, 32.0, 32.0, 6.0, with_alpha(fg, 0.06));
                    icon::draw(cv, ic, r.0 + 24.0, r.1 + 23.0, 16.0, muted);
                    let end = text.draw_fit(cv, &label, r.0 + 52.0, baseline(r, 13.5), 13.5, Weight::Medium, fg, r.2 - 140.0);
                    if !count.is_empty() {
                        text.draw(cv, &count, end + 10.0, baseline(r, 12.0), 12.0, Weight::Regular, muted);
                    }
                }
            });
            if !ran {
                lite_ui::geom::keep_hits(hits, &p.prev_hits, m.body);
            }
        }
        None => {}
    }
}

fn paint_settings(text: &mut Text, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, prev: &[(R, Hit)], s: &Settings, win: (f32, f32), hv: &dyn Fn(DHit) -> f32) {
    let th = theme::current();
    let m = s.modal;
    m.paint(cv, text, win, t("plugin.photos.settings.title"), hv(DHit::Close));
    hits.push((m.close, Hit::Dlg(DHit::Close)));
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let mut ran = false;
    clipped(cv, m.body, |cv| {
        ran = true;
        let (x, w) = (m.body.0, m.body.2);
        let mut y = m.body.1;
        field::label(cv, text, x, y + 12.0, w, t("plugin.photos.settings.folders"));
        y += 22.0;
        for (i, f) in s.folders.iter().enumerate() {
            let r = (x, y, w, FOLDER_ROW);
            let ic = if f.kind == "drive" { "ui/usb-drive" } else { "ui/folder" };
            icon::draw(cv, ic, x + 10.0, y + FOLDER_ROW / 2.0, 16.0, muted);
            let kind = match f.kind.as_str() {
                "default" => t("plugin.photos.settings.kindDefault"),
                "drive" => t("plugin.photos.settings.kindDrive"),
                _ => "",
            };
            let kw = if kind.is_empty() { 0.0 } else { text.width(kind, 12.0, Weight::Regular) + 12.0 };
            let trail = if f.kind == "custom" { 40.0 } else { 0.0 };
            text.draw_fit(cv, &f.display, x + 28.0, baseline(r, 13.5), 13.5, Weight::Regular, fg, w - 28.0 - kw - trail);
            if !kind.is_empty() {
                text.draw_right(cv, kind, x + w - trail, baseline(r, 12.0), 12.0, Weight::Regular, muted);
            }
            if f.kind == "custom" {
                let b = (x + w - 34.0, y + 6.0, 32.0, 32.0);
                let h = DHit::FolderRemove(i as u16);
                hits.push((b, Hit::Dlg(h)));
                tool_button(cv, b.0 + 16.0, b.1 + 16.0, 30.0, icons::close, muted, hv(h));
            }
            if i + 1 < s.folders.len() {
                fill_rect(cv, x, y + FOLDER_ROW - 0.5, w, 1.0, th.color("control.separator"));
            }
            y += FOLDER_ROW;
        }
        y += 8.0;
        let add = lite_ui::button::Button::new(t("plugin.photos.settings.addFolder"), lite_ui::button::ButtonKind::Secondary).icon(ic_folder_plus).size(13.0);
        let ar = (x, y, add.width(text), 34.0);
        hits.push((ar, Hit::Dlg(DHit::AddFolder)));
        add.paint(cv, text, ar, hv(DHit::AddFolder));
        y += 36.0 + 16.0;
        let dr = (x, y, w, s.drives_row.h);
        hits.push((dr, Hit::Dlg(DHit::Drives)));
        s.drives_row.paint(cv, text, dr, if s.drives { 1.0 } else { 0.0 }, hv(DHit::Drives));
        y += s.drives_row.h + 8.0;
        let pr = (x, y, w, s.places_row.h);
        hits.push((pr, Hit::Dlg(DHit::Places)));
        s.places_row.paint(cv, text, pr, if s.places { 1.0 } else { 0.0 }, hv(DHit::Places));
        y += s.places_row.h + 16.0;
        let rescan = lite_ui::button::Button::new(t("plugin.photos.settings.rescan"), lite_ui::button::ButtonKind::Secondary).size(13.0);
        let rr = (x, y, rescan.width(text), 34.0);
        hits.push((rr, Hit::Dlg(DHit::Rescan)));
        rescan.paint(cv, text, rr, hv(DHit::Rescan));
    });
    if !ran {
        lite_ui::geom::keep_hits(hits, prev, m.body);
    }
}
