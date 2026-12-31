//! Layout and painting of the library window. Painting reads the layout made
//! in `layout` and `Photos::layout_grid` and draws only what is in view: the
//! grid paints the rows of the scrolled range (a binary search finds the
//! first), and the thumbnails missing from that range are asked for once.
//!
//! The page begins at the top of the window, under the floating top (`lite_ui::top`): the
//! head (`lite_ui::head`) with the newest photo, whose picture gives the window its tint,
//! then the photos; the albums and the places have a title and cards. While photos are
//! being chosen the top is their bar.

use lite_ui::button::{tool_button, Button, ButtonKind, IconButton};
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect};
use lite_ui::compact::Action;
use lite_ui::data::{self, nav_row, NAV_ICON, NAV_ICON_X, NAV_LABEL_X};
use lite_ui::feedback::{self, Empty, Tone};
use lite_ui::field;
use lite_ui::head::{self, Content, HeadAction};
use lite_ui::icons::{self, IconFn};
use lite_ui::imageview::{paint_scaled, Quality};
use lite_ui::media::{self, Shape};
use lite_ui::overlay::Modal;
use lite_ui::tiny_skia::Color;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Mini};
use lite_ui::{chrome, i18n, icon, parts, rgba, theme, widgets, Canvas, Text, Weight, R};

use crate::model::{self, Level};
use crate::thumbs::Req;
use crate::{t, Act, DHit, Dialog, Hit, Kind, Photos, Settings, SECTIONS};

pub const PICK_ROW: f32 = 48.0;
const FOLDER_ROW: f32 = 44.0;
/// The head of a listing with no picture, and the room of an empty page.
const PLAIN_H: f32 = 190.0;
const EMPTY_H: f32 = 300.0;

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
    ic_recent => "ui/history",
    ic_folder_plus => "ui/folder-plus",
}

pub fn baseline(r: R, size: f32) -> f32 {
    (r.1 + r.3 / 2.0 + size * 0.36).round()
}

pub fn with_alpha(c: Color, a: f32) -> Color {
    rgba((c.red() * 255.0) as u8, (c.green() * 255.0) as u8, (c.blue() * 255.0) as u8, a)
}

// ---------- the top ----------

fn named(a: Act) -> Action<'static, Act> {
    let act = Action::named(a, a.icon(), a.label());
    if a.danger() {
        act.kind(lite_ui::button::ButtonKind::Danger)
    } else {
        act
    }
}

/// The app's pages: the photos with their sections at the side, the places, the albums.
pub const PAGES: [Kind; 3] = [Kind::All, Kind::Places, Kind::Albums];

/// The sections in the photos' side column, by their place in [`SECTIONS`].
pub const SIDE: [usize; 5] = [0, 1, 2, 3, 6];

pub type Pages = [(Hit, &'static str, &'static str); PAGES.len()];

pub fn pages() -> Pages {
    std::array::from_fn(|i| {
        let s = SECTIONS.iter().find(|s| s.0 == PAGES[i]).expect("a section");
        (Hit::Page(i as u8), t(s.2), s.1)
    })
}

/// The page of the strip a view belongs to.
fn page_of(k: Kind) -> usize {
    PAGES.iter().position(|p| *p == k).unwrap_or(0)
}

/// What a section is called in the side column, where the page is called the library already.
pub fn side_label(i: usize) -> &'static str {
    if SECTIONS[i].0 == Kind::All { t("plugin.photos.widget.sourceAll") } else { t(SECTIONS[i].2) }
}

/// What the page can do, for the top and the window's menu.
pub fn top_actions(p: &Photos) -> Vec<Action<'static, Act>> {
    let grid = p.view.is_grid() && p.view_level().is_some();
    let mut v = Vec::new();
    if p.view.is_grid() {
        v.push(named(Act::Select).active(p.selecting).disabled(p.rows.is_empty()));
    }
    if grid {
        v.push(named(Act::ZoomOut).disabled(p.level == Level::Year));
        v.push(named(Act::ZoomIn).disabled(p.level == Level::Day));
    }
    v.push(named(Act::Scan).in_menu());
    v.push(named(Act::Import).in_menu());
    v
}

/// What the head offers after the slideshow: the open album's, the trash's.
pub fn head_actions(p: &Photos) -> Vec<Action<'static, Act>> {
    let mut v = Vec::new();
    if p.view.is_grid() && p.view.kind != Kind::Trash && !p.rows.is_empty() {
        v.push(named(Act::Slideshow));
        v.push(named(Act::Open));
    }
    match p.view.kind {
        Kind::Album(_) => {
            v.push(named(Act::RenameAlbum));
            v.push(named(Act::DeleteAlbum));
        }
        Kind::Trash if !p.rows.is_empty() => v.push(named(Act::EmptyTrash)),
        _ => {}
    }
    v
}

pub fn sel_actions(p: &Photos) -> Vec<Action<'static, Act>> {
    let none = p.sel.is_empty();
    let mut v = vec![named(Act::SelectAll)];
    if p.view.kind == Kind::Trash {
        v.push(named(Act::Restore).disabled(none));
        v.push(named(Act::DeleteForever).disabled(none));
    } else {
        v.push(named(Act::Favorite).disabled(none));
        v.push(named(Act::AddToAlbum).disabled(none));
        if matches!(p.view.kind, Kind::Album(_)) {
            v.push(named(Act::RemoveFromAlbum).disabled(none));
        }
        v.push(named(Act::Export).disabled(none));
        v.push(named(Act::Trash).disabled(none));
    }
    v
}

/// What the top of the window has now: while photos are being chosen, what can be done
/// with them.
pub fn fill<'a>(p: &Photos, pages: &'a Pages) -> Fill<'a, Hit> {
    let hit = |a: Action<'static, Act>| {
        let mut b = Action::named(Hit::Act(a.id), a.id.icon(), a.label).active(a.active).disabled(a.disabled).kind(a.kind);
        b.in_menu = a.in_menu;
        b
    };
    if p.selecting {
        let actions = sel_actions(p).into_iter().map(hit).collect();
        return Fill { back: Some((Hit::Act(Act::Done), Act::Done.label())), actions, ..Fill::default() };
    }
    let mut actions: Vec<_> = top_actions(p).into_iter().map(hit).collect();
    let at = actions.iter().position(|a| a.in_menu).unwrap_or(actions.len());
    actions.insert(at, Action::named(Hit::Tags, "ui/filter", t("lite.photos.filters")).active(p.tags.is_open()));
    Fill {
        pages,
        page: page_of(p.view.rail_kind()),
        back: p.view.prev.is_some().then(|| (Hit::Back, t("plugin.photos.back"))),
        search: Some((Hit::Search, t("plugin.photos.search.placeholder"))),
        searching: p.search.focused || !p.search.is_empty(),
        actions,
        settings: Some((Hit::Act(Act::Settings), Act::Settings.label())),
        new: (p.view.kind == Kind::Albums).then(|| (Hit::Act(Act::NewAlbum), "ui/plus", Act::NewAlbum.label())),
    }
}

/// Whether the top is a bar: the page is scrolled, or photos are being chosen.
pub fn barred(p: &Photos) -> bool {
    !p.on_board && (p.selecting || top::scrolled(p.scroll.offset()))
}

/// What stands over the start of the page: the top; nothing on a board.
pub fn over(p: &Photos) -> f32 {
    if p.on_board { 0.0 } else { top::H }
}

fn paint_top(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let pages = pages();
    let fill = fill(p, &pages);
    let off = |h: &Hit| fill.actions.iter().any(|a| a.id == *h && a.disabled);
    hits.extend(p.top.hits().map(|(r, k)| (r, k.unwrap_or(Hit::More))).filter(|(_, h)| !off(h)));
    let field = p.top.field;
    if let Some(r) = field {
        hits.push((r, Hit::Search));
        if let Some(c) = field::search_parts(r, !p.search.is_empty()).clear {
            hits.push((c, Hit::SearchClear));
        }
    }
    let bar = barred(p);
    let title = if !bar {
        String::new()
    } else if p.selecting {
        let n = p.sel.len();
        i18n::tp("plugin.photos.count.selected", n as i64, &[("count", &n.to_string())])
    } else {
        p.title()
    };
    let side = top::MINI_PX as u32;
    let picture = if bar && !p.selecting { p.head_id.and_then(|id| p.thumbs.as_mut().and_then(|t| t.get(id, side))) } else { None };
    let fx = &p.fx;
    let mini = (!title.is_empty()).then_some(Mini { picture: picture.as_deref(), title: &title });
    p.top.paint(cv, &mut p.text, &fill, mini, bar, |h| fx.get(h), fx.get(Hit::More));
    if let Some(r) = field {
        let hint = if r.2 < 90.0 { "" } else { t("plugin.photos.search.placeholder") };
        field::search_bar(cv, &mut p.text, r, &p.search, hint, p.fx.get(Hit::Search), p.fx.get(Hit::SearchClear));
    }
}

// ---------- the head ----------

/// The app's own tint, where the page shows no picture.
pub const OWN: Tint = Tint::new(235.0, 0.05);

/// The photo in the page's head: the album's cover, else the first of the listing.
pub fn head_photo(p: &Photos) -> Option<i64> {
    if p.rows.is_empty() || p.view.kind == Kind::Trash || !p.view.is_grid() {
        return None;
    }
    let cover = match p.view.kind {
        Kind::Album(id) => p.albums.iter().find(|a| a.id == id).and_then(|a| a.cover),
        _ => None,
    };
    cover.filter(|c| p.rows.iter().any(|r| r.id == *c)).or(p.rows.first().map(|r| r.id))
}

/// The tint of what the window shows; the trash has the plain page.
pub fn tint(p: &Photos) -> Option<Tint> {
    if p.view.kind == Kind::Trash {
        return None;
    }
    Some(p.head_id.and_then(|_| p.backs.as_ref().and_then(|b| b.tint(0))).unwrap_or(OWN))
}

pub fn items(n: usize) -> String {
    i18n::tp("plugin.photos.count.items", n as i64, &[("count", &n.to_string())])
}

fn capital(s: String) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => s,
    }
}

/// Lays the head of a listing out: what it is, its newest photo's day, how many there are.
fn layout_head(p: &mut Photos, x: f32, w: f32) {
    p.head_id = head_photo(p);
    if let Some(id) = p.head_id {
        p.ensure_sources(&[id]);
    }
    let first = p.rows.iter().find(|r| Some(r.id) == p.head_id).or(p.rows.first());
    let section = SECTIONS.iter().position(|s| s.0 == p.view.kind);
    let n = items(p.rows.len());
    let (eyebrow, title, sub) = match p.view.kind {
        Kind::Trash => (String::new(), p.title(), if p.rows.is_empty() { String::new() } else { n }),
        Kind::Album(_) => (t("plugin.photos.info.albums").to_string(), p.title(), n),
        Kind::Results => (t(if p.view.filter.place_key.is_some() { "plugin.photos.info.place" } else { "plugin.photos.results" }).to_string(), p.title(), n),
        Kind::Search => (t("plugin.photos.results").to_string(), p.view.title.clone(), n),
        _ => {
            let name = section.map(side_label).unwrap_or_default().to_string();
            let place = p.head_id.and_then(|id| p.head_place.as_ref().filter(|(i, _)| *i == id)).map(|(_, s)| s.clone()).unwrap_or_default();
            let day = first.map(|r| capital(model::taken_label(r.taken_ts, false))).unwrap_or_default();
            (name, day, [place, n].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "))
        }
    };
    let kind = match (p.head_id, section) {
        (None, _) => head::Kind::Plain,
        (Some(_), Some(_)) => head::Kind::Full,
        _ => head::Kind::Right,
    };
    let acts = head_actions(p);
    let actions = acts.iter().enumerate().map(|(i, a)| if i == 0 && a.id == Act::Slideshow { HeadAction::Key("ui/play", a.label.into()) } else { HeadAction::Round(a.id.icon(), a.label.into(), false) }).collect();
    let min_height = if p.head_id.is_none() { PLAIN_H } else { 0.0 };
    p.head.x = x;
    p.head.layout(&p.text, w, &Content { kind, eyebrow: &eyebrow, title: &title, sub: &sub, actions, min_height, ..Content::default() });
}

fn paint_head(p: &mut Photos, cv: &mut Canvas) {
    let top = p.lay.body.1 - p.scroll.offset();
    let spec = p.head.spec(cv.scale());
    let src = p.head_id.and_then(|id| p.sources.get(&id));
    let made = match (&mut p.backs, src) {
        (Some(b), Some(src)) => {
            let id = format!("{}:{}:{}", src.path.display(), src.mtime, src.rotation);
            b.head(0, &id, &spec, || {
                let src = src.clone();
                Box::new(move || crate::thumbs::whole(&src))
            })
        }
        _ => None,
    };
    let acts = head_actions(p);
    let fx = &p.fx;
    p.head.paint(cv, &mut p.text, top, made.as_deref(), |i| acts.get(i).map_or(0.0, |a| fx.get(Hit::HeadAct(a.id))));
}

// ---------- layout ----------

/// Whether the photos' sections are shown: on the page of the photos, not in an album, a
/// place or a search.
fn sections_shown(p: &Photos) -> bool {
    !p.on_board && !p.view.is_content() && page_of(p.view.kind) == 0
}

/// Whether the sections are a line of chips (a narrow window).
pub fn chips_line(p: &Photos) -> bool {
    p.lay.compact && sections_shown(p)
}

/// The left edge and the width of a page's content.
pub fn column(p: &Photos) -> (f32, f32) {
    if p.on_board {
        // The widget has edges of its own; the bar of the scroll stands at the right.
        return (p.lay.body.0, (p.lay.body.2 - crate::face::BAR).max(1.0));
    }
    let pad = parts::page_pad(p.lay.body.2);
    (p.lay.body.0 + pad, (p.lay.body.2 - 2.0 * pad).max(1.0))
}

pub fn layout(p: &mut Photos) {
    let (w, h) = (p.w, p.h);
    if w < 1.0 {
        return;
    }
    if p.on_board {
        return crate::face::layout(p);
    }
    let compact = w <= chrome::NARROW;
    p.lay.compact = compact;
    let pages = pages();
    let fill = fill(p, &pages);
    p.top.layout(&p.text, w, &fill);
    p.lay.search = p.top.field.unwrap_or_default();
    let rail_w = if sections_shown(p) && !compact { if w <= 960.0 { 210.0 } else { parts::SIDE_W } } else { 0.0 };
    p.lay.rail = (0.0, 0.0, rail_w, h);
    p.lay.status = Default::default();
    layout_rail(p);
    p.lay.body = (rail_w, 0.0, (w - rail_w).max(0.0), h);
    let body = p.lay.body;
    let (x0, cw) = column(p);
    // The page: its head, or a title over the cards; the sections of a narrow window; the
    // pinned tags; then the photos or the cards.
    let mut y;
    if p.view.is_grid() {
        layout_head(p, body.0, body.2);
        y = p.head.h + if compact { 6.0 } else { 14.0 };
    } else {
        p.head_id = None;
        let aside = match p.view.kind {
            Kind::Albums => i18n::tp("plugin.photos.count.albums", p.albums.len() as i64, &[("count", &p.albums.len().to_string())]),
            _ => i18n::tp("plugin.photos.count.places", p.places.len() as i64, &[("count", &p.places.len().to_string())]),
        };
        let title = p.title();
        p.page_title.layout(&p.text, (x0, top::H + 14.0, cw), parts::title_size(w), &title, &aside, 0);
        y = top::H + 14.0 + p.page_title.h + 20.0;
    }
    p.lay.chips_y = y;
    if chips_line(p) {
        let text = &p.text;
        p.chips.layout(SIDE.iter().map(|i| data::chip_width(text, side_label(*i), true, false)), cw);
        if let Some(i) = SIDE.iter().position(|i| SECTIONS[*i].0 == p.view.kind) {
            p.chips.reveal(i);
        }
        y += data::CHIP_H + 10.0;
        if p.scan.running || p.naming {
            p.lay.status = (x0, y, cw, 30.0);
            y += 34.0;
        }
    }
    // The pinned tags; the one in use is among them only when it is pinned: the head says it.
    let active = p.active_tags().into_iter().filter(|t| p.tags.pins.has(&t.id)).collect();
    p.tags.set_active(active);
    let row = if p.selecting { 0.0 } else { p.tags.row_h() };
    p.tags.place(&p.text, (x0, y, if row > 0.0 { cw } else { 0.0 }, row));
    p.lay.tags_y = y;
    y += row;
    p.lay.grid_y = y;
    layout_cards(p);
    if is_empty(p) {
        let (r, text) = (empty_rect(p), empty_state(p).2);
        p.empty_h = p.empty.layout(&p.text, text, r.2);
    }
}

/// The cards of the albums or the places, from the page's top.
pub fn layout_cards(p: &mut Photos) {
    p.lay.cards.clear();
    let n = match p.view.kind {
        Kind::Albums => p.albums.len(),
        Kind::Places => p.places.len(),
        _ => return,
    };
    let (x, w) = column(p);
    let y0 = p.lay.grid_y;
    let (cols, cw) = media::grid(w, if p.lay.compact { media::CARD_MIN_NARROW } else { media::CARD_MIN }, media::GAP);
    let ch = media::card_height_for(cw, Shape::Square);
    p.lay.cards.extend((0..n).map(|i| (media::grid_x(x, w, cols, media::GAP, i % cols), y0 + (i / cols) as f32 * (ch + media::GAP), cw, ch)));
}

/// How tall what comes under the head is.
pub fn content_h(p: &Photos) -> f32 {
    let end = p.lay.cards.last().map(|r| r.1 + r.3).unwrap_or(p.lay.grid_y);
    let end = if p.view.is_grid() { p.lay.grid_y + p.grid.height } else { end };
    if end <= p.lay.grid_y { p.lay.grid_y + EMPTY_H } else { end + if p.lay.compact { 24.0 } else { 30.0 } }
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
    if p.on_board {
        crate::face::paint(p, cv, &mut hits, &mut want);
    } else if p.editor.is_some() {
        crate::editor::paint(p, cv, &mut hits);
    } else if p.viewer.is_some() {
        crate::viewer::paint(p, cv, &mut hits);
    } else {
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        paint_body(p, cv, &mut hits, &mut want);
        paint_rail(p, cv, &mut hits);
        paint_top(p, cv, &mut hits);
    }
    p.modal_from = hits.len();
    paint_dialogs(p, cv, &mut hits);
    if let Some((m, _)) = &p.menu {
        hits.push((m.area(), Hit::Modal));
        m.paint(cv, &mut p.text);
    }
    if p.top.bar.menu_open() {
        let pages = pages();
        let fill = fill(p, &pages);
        p.top.paint_menu(cv, &mut p.text, &fill, |_| 0.0);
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

/// Where the sections stand now, and the scan's progress under them.
pub fn layout_rail(p: &mut Photos) {
    let rail_w = p.lay.rail.2;
    p.lay.sections.clear();
    if rail_w <= 0.0 {
        return;
    }
    // The progress stands under the sections, or at the foot of a short window.
    let foot = if p.scan.running || p.naming { 44.0 } else { 0.0 };
    let rh = theme::line(parts::ROW_ONE);
    let at = |i: usize| i as f32 * rh;
    let on = SIDE.iter().position(|i| SECTIONS[*i].0 == p.view.kind).map(|i| (at(i), at(i) + rh));
    let all = at(SIDE.len()) + 6.0;
    let top = parts::SIDE_TOP;
    p.side.place((0.0, top, rail_w, (p.lay.rail.3 - top - foot).max(0.0)), all, on);
    p.lay.sections.extend((0..SIDE.len()).map(|i| p.side.row(at(i), rh, parts::SIDE_PAD)));
    p.lay.status = (parts::SIDE_PAD, top + all.min(p.side.area().3) + 2.0, rail_w - 2.0 * parts::SIDE_PAD, 36.0);
}

fn paint_rail(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let r = p.lay.rail;
    if r.2 < 1.0 {
        return;
    }
    layout_rail(p);
    hits.extend(SIDE.iter().enumerate().filter_map(|(k, i)| Some((p.side.seen(p.lay.sections[k])?, Hit::Section(*i as u8)))));
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    parts::side_ground(cv, r);
    let side = std::mem::take(&mut p.side);
    side.paint(cv, |cv| {
        for (k, i) in SIDE.iter().enumerate() {
            let r = p.lay.sections[k];
            let label = p.text.fit(side_label(*i), 14.0, Weight::Medium, r.2 - NAV_LABEL_X - 8.0);
            let fg = nav_row(cv, &mut p.text, r, &label, "", Tone::Neutral, SECTIONS[*i].0 == p.view.kind, p.fx.get(Hit::Section(*i as u8)));
            icon::draw(cv, SECTIONS[*i].1, r.0 + NAV_ICON_X, r.1 + r.3 / 2.0, NAV_ICON, fg);
        }
    });
    p.side = side;
    let r = p.lay.status;
    paint_status(p, cv, r);
}

/// How far the scan is, in words.
pub fn status_words(p: &Photos) -> Option<String> {
    let s = &p.scan;
    if s.running {
        Some(if s.total > 0 && s.phase == "reading" {
            i18n::tf("plugin.photos.scan.progress", &[("done", &s.done.to_string()), ("total", &s.total.to_string())])
        } else {
            t("plugin.photos.scan.listing").to_string()
        })
    } else {
        p.naming.then(|| t("plugin.photos.scan.places").to_string())
    }
}

/// The scan's progress: a spinner and how far it is.
fn paint_status(p: &mut Photos, cv: &mut Canvas, r: R) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let Some(text) = status_words(p) else { return };
    let s = &p.scan;
    let muted = theme::current().color("palette.muted");
    feedback::spinner(cv, r.0 + 20.0, r.1 + r.3 / 2.0, 14.0, s.done as f32 * 0.6, muted);
    p.text.draw_fit(cv, &text, r.0 + 36.0, baseline(r, 12.5), 12.5, Weight::Regular, muted, r.2 - 40.0);
}

/// Where the scan's progress stands on screen.
pub fn status_area(p: &Photos) -> R {
    if let Some(f) = &p.face {
        return f.loom.say_area();
    }
    let r = p.lay.status;
    if chips_line(p) { (r.0, r.1 - p.scroll.offset(), r.2, r.3) } else { r }
}

/// The line of the sections on screen (a narrow window).
pub fn chips_view(p: &Photos) -> R {
    let (x0, cw) = column(p);
    (x0, p.lay.body.1 + p.lay.chips_y - p.scroll.offset(), cw, data::CHIP_H)
}

/// The part of `r` inside `clip`, if any.
fn intersect(r: R, clip: R) -> Option<R> {
    let (x0, y0) = (r.0.max(clip.0), r.1.max(clip.1));
    let (x1, y1) = ((r.0 + r.2).min(clip.0 + clip.2), (r.1 + r.3).min(clip.1 + clip.3));
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}

/// What can be pressed on the page, where it shows: under a bar there is nothing.
pub fn body_hits(p: &Photos, hits: &mut Vec<(R, Hit)>) {
    let b = p.lay.body;
    let open = if barred(p) { (b.0, b.1 + top::H, b.2, (b.3 - top::H).max(0.0)) } else { b };
    let dy = b.1 - p.scroll.offset();
    let mut push = |r: R, h: Hit| hits.extend(intersect(r, open).map(|r| (r, h)));
    if p.view.is_grid() {
        for (r, a) in p.head.actions.iter().zip(head_actions(p)) {
            push((r.0, r.1 + dy, r.2, r.3), Hit::HeadAct(a.id));
        }
    }
    if chips_line(p) {
        let v = chips_view(p);
        push(v, Hit::ChipStrip);
        for (k, r) in p.chips.visible(v) {
            if let Some(r) = intersect(r, v) {
                push(r, Hit::Section(SIDE[k] as u8));
            }
        }
    }
    for (i, r) in p.lay.cards.iter().enumerate() {
        push((r.0, r.1 + dy, r.2, r.3), if p.view.kind == Kind::Albums { Hit::Album(i as u32) } else { Hit::Place(i as u32) });
    }
    if let Some(r) = empty_action(p) {
        push(r, Hit::EmptyAction);
    }
    if !p.view.is_grid() || p.rows.is_empty() {
        return;
    }
    let (x0, y0) = (column(p).0, dy + p.lay.grid_y);
    let from = model::first_row_at(&p.grid.rows, open.1 - y0);
    for row in p.grid.rows[from..].iter().take_while(|r| y0 + r.top < open.1 + open.3).filter(|r| r.header) {
        push((x0, y0 + row.top, column(p).1, row.height), Hit::Group(row.group as u32));
    }
    for (r, i) in cells(p) {
        push(r, Hit::Cell(i as u32));
    }
}

/// The photos of the grid that show, at least in part: where, and which row of the listing.
pub fn cells(p: &Photos) -> Vec<(R, usize)> {
    let b = p.lay.body;
    let (x0, y0) = (column(p).0, b.1 - p.scroll.offset() + p.lay.grid_y);
    let (cell, gap) = (p.grid.cell, p.grid.gap);
    let from = model::first_row_at(&p.grid.rows, b.1 - y0);
    let rows = p.grid.rows[from..].iter().take_while(|r| y0 + r.top < b.1 + b.3).filter(|r| !r.header);
    rows.flat_map(|row| (row.start..row.end).map(move |i| (((x0 + (i - row.start) as f32 * (cell + gap)).round(), (y0 + row.top).round(), cell, cell), i))).collect()
}

pub fn paint_body(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<(i64, u32)>) {
    let body = p.lay.body;
    if body.2 < 1.0 || body.3 < 1.0 {
        return;
    }
    body_hits(p, hits);
    let dy = body.1 - p.scroll.offset();
    // The pictures a card or a cell is missing are asked for by the paint that shows them.
    if barred(p) && !p.selecting {
        if let Some(id) = p.head_id {
            let side = top::MINI_PX as u32;
            if p.thumbs.as_mut().is_some_and(|t| t.get(id, side).is_none() && !t.failed(id)) {
                want.push((id, side));
            }
        }
    }
    p.tags.view = if barred(p) { (body.0, body.1 + top::H, body.2, (body.3 - top::H).max(0.0)) } else { body };
    p.tags.shift_to(p.lay.tags_y + dy);
    p.scroll.pane(cv, body);
    clipped(cv, body, |cv| {
        if p.on_board {
        } else if p.view.is_grid() {
            paint_head(p, cv);
        } else {
            head::tone_down(cv, (body.0, dy, body.2, 280.0));
            p.page_title.paint(cv, &mut p.text, dy);
        }
        if chips_line(p) {
            paint_chips(p, cv);
            let r = status_area(p);
            paint_status(p, cv, r);
        }
        p.tags.paint_row(cv, &mut p.text);
        match p.view.kind {
            Kind::Albums | Kind::Places => paint_cards(p, cv, want),
            _ => paint_grid(p, cv, want),
        }
    });
    if p.scroll.scrolls() {
        let over = over(p);
        p.scroll.paint_bar(cv, (body.0, body.1 + over, body.2, (body.3 - over).max(0.0)));
    }
}

fn paint_chips(p: &mut Photos, cv: &mut Canvas) {
    const ICONS: [IconFn; SIDE.len()] = [ic_image, ic_star, ic_video, ic_recent, ic_trash];
    let v = chips_view(p);
    let (chips, text, fx, on) = (&p.chips, &mut p.text, &p.fx, p.view.kind);
    clipped(cv, v, |cv| {
        for (k, r) in chips.visible(v) {
            let i = SIDE[k];
            data::chip(cv, text, r, side_label(i), Some(ICONS[k]), SECTIONS[i].0 == on, fx.get(Hit::Section(i as u8)), None);
        }
        chips.paint_fades(cv, v, theme::current().color("palette.panel"));
    });
}

/// The empty page of a view: icon, title, text, and whether it offers a folder.
pub fn empty_state(p: &Photos) -> (&'static str, &'static str, &'static str, Option<&'static str>) {
    let folder = Some(t("plugin.photos.settings.addFolder"));
    match p.view.kind {
        Kind::Results | Kind::Search => ("ui/search", t("plugin.photos.empty.noMatch"), "", None),
        Kind::Favorites => ("ui/star", t("plugin.photos.empty.favorites"), t("plugin.photos.empty.favoritesBody"), None),
        Kind::Videos => ("ui/video", t("plugin.photos.empty.videos"), "", None),
        Kind::Trash => ("ui/trash", t("plugin.photos.empty.trash"), "", None),
        Kind::Album(_) => ("ui/layers", t("plugin.photos.empty.album"), t("plugin.photos.empty.albumBody"), None),
        Kind::Albums => ("ui/layers", t("plugin.photos.section.albums"), t("plugin.photos.empty.albumBody"), Some(t("plugin.photos.album.new"))),
        Kind::Places => ("ui/pin", t("plugin.photos.empty.places"), t("plugin.photos.empty.placesBody"), None),
        _ if p.scan.running => ("ui/image", t("plugin.photos.scan.listing"), "", None),
        _ => ("ui/image", t("plugin.photos.empty.title"), t("plugin.photos.empty.body"), folder),
    }
}

/// Whether the page has nothing to show.
pub fn is_empty(p: &Photos) -> bool {
    p.loaded && if p.view.is_grid() { p.rows.is_empty() } else { p.lay.cards.is_empty() }
}

/// Where the empty page's texts stand on screen.
pub fn empty_rect(p: &Photos) -> R {
    let body = p.lay.body;
    let w = body.2.min(420.0);
    ((body.0 + (body.2 - w) / 2.0).round(), (body.1 + p.lay.grid_y - p.scroll.offset() + 26.0).round(), w, 0.0)
}

fn empty_action(p: &Photos) -> Option<R> {
    let label = if is_empty(p) { empty_state(p).3? } else { return None };
    let w = Button::new(label, ButtonKind::Primary).width(&p.text);
    Some(Empty::action(empty_rect(p), p.empty_h, w))
}

fn paint_empty(p: &mut Photos, cv: &mut Canvas) {
    let (icon_name, title, text, action) = empty_state(p);
    let r = empty_rect(p);
    p.empty.paint_in(cv, &mut p.text, (r.0, r.1 - 24.0, r.2, p.empty_h + 48.0), icon_name, title, text);
    if let (Some(label), Some(b)) = (action, empty_action(p)) {
        Button::new(label, ButtonKind::Primary).paint(cv, &mut p.text, b, p.fx.get(Hit::EmptyAction));
    }
}

fn paint_grid(p: &mut Photos, cv: &mut Canvas, want: &mut Vec<(i64, u32)>) {
    if is_empty(p) {
        return paint_empty(p, cv);
    }
    let body = p.lay.body;
    let th = theme::current();
    let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
    let on_accent = th.color("palette.on_accent");
    let cell_bg = th.color("palette.soft");
    let (x0, cw) = column(p);
    let y0 = body.1 - p.scroll.offset() + p.lay.grid_y;
    let clip = cv.clip();
    let (top, bottom) = (clip.1.max(body.1) - y0, (clip.1 + clip.3).min(body.1 + body.3) - y0);
    let cell = p.grid.cell;
    let cs = cell.round() as u32;
    // What is missing in all of the view: the list replaces the last one, and a step of the
    // scroll paints a strip only.
    if let Some(th) = p.thumbs.as_mut() {
        let from = model::first_row_at(&p.grid.rows, body.1 - y0);
        for row in p.grid.rows[from..].iter().take_while(|r| r.top < body.1 + body.3 - y0).filter(|r| !r.header) {
            want.extend(p.rows[row.start..row.end].iter().filter(|r| !th.failed(r.id) && th.get(r.id, cs).is_none()).map(|r| (r.id, cs)));
        }
    }
    let gap = p.grid.gap;
    let round = Shape::Square.radius(cell);
    let white = rgba(255, 255, 255, 1.0);
    let from = model::first_row_at(&p.grid.rows, top);
    let rows: Vec<model::GridRow> = p.grid.rows[from..].iter().take_while(|r| r.top < bottom).copied().collect();
    for row in &rows {
        let y = y0 + row.top;
        if row.header {
            let g = p.groups[row.group];
            let label = capital(model::group_label(g.key, p.rows[row.start].taken_ts));
            let base = (y + 27.0).round();
            let end = p.text.draw_fit(cv, &label, x0, base, 15.0, Weight::Bold, fg, cw - 100.0);
            p.text.draw(cv, &(g.end - g.start).to_string(), end + 9.0, base, 12.5, Weight::Regular, muted);
            let hv = p.fx.get(Hit::Group(row.group as u32));
            if p.selecting || hv > 0.0 {
                IconButton::new("ui/check").size(17.0).color(muted).paint(cv, (x0 + cw - 34.0, y + 5.0, 34.0, 34.0), hv);
            }
            continue;
        }
        for i in row.start..row.end {
            let r = &p.rows[i];
            let x = (x0 + (i - row.start) as f32 * (cell + gap)).round();
            let yy = y.round();
            if !cv.visible(x, yy, cell, cell) {
                continue;
            }
            let selected = p.selecting && p.sel.contains(&r.id);
            match p.thumbs.as_mut().and_then(|t| t.get(r.id, cs)) {
                Some(pm) if selected => {
                    let s = (cell * 0.88).round();
                    fill_rrect(cv, x, yy, cell, cell, round, with_alpha(accent, 0.35));
                    paint_scaled(cv, pm.as_ref().as_ref(), (x + (cell - s) / 2.0, yy + (cell - s) / 2.0, s, s), (x, yy, cell, cell), Quality::Best);
                }
                Some(pm) => lite_ui::canvas::blend_pixmap_px(cv, pm.as_ref().as_ref(), 0, 0, pm.width(), pm.height(), x as i32, yy as i32),
                None => {
                    fill_rrect(cv, x, yy, cell, cell, round, cell_bg);
                    if p.thumbs.as_ref().is_some_and(|t| t.failed(r.id)) {
                        icon::draw(cv, if r.video { "ui/video" } else { "ui/image" }, x + cell / 2.0, yy + cell / 2.0, 22.0, muted);
                    }
                }
            }
            if r.video && cell >= 60.0 {
                let dur = if r.seconds > 0 { model::format_duration(r.seconds) } else { String::new() };
                let tw = if dur.is_empty() { 0.0 } else { p.text.width(&dur, 11.0, Weight::Medium) + 3.0 };
                let bw = 22.0 + tw;
                let br = (x + cell - 8.0 - bw, yy + cell - 8.0 - 20.0, bw, 20.0);
                fill_rrect(cv, br.0, br.1, br.2, br.3, 10.0, rgba(0, 0, 0, 0.5));
                icons::play(cv, br.0 + 11.0, br.1 + 10.0, 10.0, white);
                if !dur.is_empty() {
                    p.text.draw(cv, &dur, br.0 + 18.0, br.1 + 14.0, 11.0, Weight::Medium, white);
                }
            }
            if r.favorite && cell >= 60.0 {
                let (cx, cy) = (x + 8.0 + 10.0, yy + cell - 8.0 - 10.0);
                fill_circle(cv, cx, cy, 10.0, rgba(0, 0, 0, 0.5));
                icon::draw(cv, "ui/star", cx, cy, 13.0, white);
            }
            if p.selecting {
                let (cx, cy) = (x + 7.0 + 11.0, yy + 7.0 + 11.0);
                if selected {
                    fill_circle(cv, cx, cy, 11.0, accent);
                    icons::check(cv, cx, cy, 14.0, on_accent);
                } else {
                    fill_circle(cv, cx, cy, 11.0, white);
                    fill_circle(cv, cx, cy, 9.0, rgba(0, 0, 0, 0.35));
                }
            }
        }
    }
}

/// The albums or the places, a card each.
fn paint_cards(p: &mut Photos, cv: &mut Canvas, want: &mut Vec<(i64, u32)>) {
    if is_empty(p) {
        return paint_empty(p, cv);
    }
    let body = p.lay.body;
    let dy = body.1 - p.scroll.offset();
    for i in 0..p.lay.cards.len() {
        let c = p.lay.cards[i];
        let r = (c.0, c.1 + dy, c.2, c.3);
        if r.1 >= body.1 + body.3 || r.1 + r.3 <= body.1 {
            continue;
        }
        let (cover, name, n, h, fallback) = if p.view.kind == Kind::Albums {
            let a = &p.albums[i];
            (a.cover, a.name.as_str(), a.count, Hit::Album(i as u32), "ui/layers")
        } else {
            let a = &p.places[i];
            (a.cover, if a.name.is_empty() { t("plugin.photos.places.unnamed") } else { a.name.as_str() }, a.count, Hit::Place(i as u32), "ui/pin")
        };
        let side = c.2.round() as u32;
        let art = cover.and_then(|id| p.thumbs.as_mut().and_then(|t| t.get(id, side)));
        if let (None, Some(id)) = (&art, cover) {
            if !p.thumbs.as_ref().is_some_and(|t| t.failed(id)) {
                want.push((id, side));
            }
        }
        if !cv.visible(r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 8.0) {
            continue;
        }
        let sub = items(n.max(0) as usize);
        media::Card { art: art.as_deref(), icon: fallback, title: name, sub: &sub, shape: Shape::Square, lifts: true, hover: p.fx.get(h), ..Default::default() }.paint(cv, &mut p.text, r);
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
