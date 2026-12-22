//! Layout and painting of the window. Painting reads the layout made in
//! `layout` and draws only what is in view: the blocks of the scrolled range
//! (a long song list paints its visible rows only, found by index), and the
//! covers missing from that range are asked for once.

use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_rect, fill_rrect};
use lite_ui::compact::{is_compact, Action};
use lite_ui::data::{self, nav_row, selected_fill, NAV_ICON_X};
use lite_ui::feedback::{self, Tone};
use lite_ui::field::{self, SEARCH_H};
use lite_ui::geom::R;
use lite_ui::media::{self, HeroItem, Shape, SHELF_HEAD_H};
use lite_ui::chipstrip::ChipStrip;
use lite_ui::overlay::{Modal, Sheet};
use lite_ui::tiny_skia::Color;
use lite_ui::{editorial, i18n, icon, icons, rgba, theme, widgets, Canvas, Text, Weight};

use crate::covers::{self, Key};
use crate::model::{self, Block, CardKind};
use crate::{bar, t, Act, DHit, Dialog, FilterSurface, Filters, Hit, Music, Section, Settings, BAR, LIB_VIEWS, PAD, RAIL_ICONS, RAIL_OPEN, SECTIONS};

pub const ROW_H: f32 = 52.0;
pub const FOLDER_H: f32 = 48.0;
const VIEW_H: f32 = 36.0;
const TITLE_H: f32 = 40.0;
const GAP: f32 = 14.0;
const FOLDER_ROW: f32 = 44.0;

pub fn baseline(r: R, size: f32) -> f32 {
    (r.1 + r.3 / 2.0 + size * 0.36).round()
}

/// The part of `r` inside `clip`, if any.
pub fn intersect(r: R, clip: R) -> Option<R> {
    let x0 = r.0.max(clip.0);
    let y0 = r.1.max(clip.1);
    let x1 = (r.0 + r.2).min(clip.0 + clip.2);
    let y1 = (r.1 + r.3).min(clip.1 + clip.3);
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}

pub fn with_alpha(c: Color, a: f32) -> Color {
    rgba((c.red() * 255.0) as u8, (c.green() * 255.0) as u8, (c.blue() * 255.0) as u8, a)
}

fn ic(a: Act) -> Action<'static, Act> {
    Action::icon(a, icons::more, a.label())
}

pub fn top_actions(p: &Music) -> Vec<Action<'static, Act>> {
    let mut v = Vec::new();
    if p.saved.section == Section::Library {
        v.push(ic(Act::Rescan));
    }
    v.push(ic(Act::Settings));
    if p.has_player() {
        v.push(ic(Act::Queue).active(p.queue_open));
    }
    v
}

/// The buttons of a page head (Play all, Shuffle, ...): their rects in a row
/// starting at (x, y).
pub fn page_buttons(text: &Text, acts: &[Act], x: f32, y: f32, room: f32, compact: bool) -> Vec<R> {
    let mut out = Vec::new();
    let mut bx = x;
    for (i, a) in acts.iter().enumerate() {
        let kind = if i == 0 { ButtonKind::Primary } else { ButtonKind::Secondary };
        // Compact pages keep the first two labels; the rest become icons.
        let w = if compact && i >= 2 { 36.0 } else { Button::new(a.label(), kind).width(text) };
        if bx + w > x + room && !out.is_empty() {
            break;
        }
        out.push((bx, y, w, 36.0));
        bx += w + 8.0;
    }
    out
}

// ---------- layout ----------

pub fn layout(p: &mut Music) {
    let (w, h) = (p.w, p.h);
    if w < 1.0 {
        return;
    }
    let compact = is_compact(w);
    p.lay.compact = compact;
    p.lay.bar = (0.0, 0.0, w, BAR);
    // The window controls (lite-ui's chrome), Back, the sections, the search, the tools.
    let mut x = lite_ui::chrome::INSET - 4.0;
    p.lay.back = None;
    if !p.trail.is_empty() || !p.query.is_empty() {
        p.lay.back = Some((x, ((BAR - 36.0) / 2.0).round(), 36.0, 36.0));
        x += 40.0;
    }
    p.lay.sections.clear();
    for (_, _, key) in SECTIONS.iter() {
        let sw = if compact { 38.0 } else { (p.text.width(t(key), 13.5, Weight::Medium) + 46.0).ceil() };
        p.lay.sections.push((x, ((BAR - 36.0) / 2.0).round(), sw, 36.0));
        x += sw + 2.0;
    }
    x += 8.0;
    let acts = top_actions(p);
    let tools_w = if compact { 40.0 } else { acts.len() as f32 * 40.0 };
    let search_w = (w - x - tools_w - 16.0).clamp(80.0, 360.0);
    p.lay.search = (x, ((BAR - SEARCH_H) / 2.0).round(), search_w, SEARCH_H);
    let tx = x + search_w + 8.0;
    p.top_bar.layout(&p.text, &acts, (tx, ((BAR - 36.0) / 2.0).round(), (w - 8.0 - tx).max(0.0), 36.0), compact);
    // The player bar.
    let ph = if p.has_player() { bar::height(compact) } else { 0.0 };
    p.lay.player = (0.0, h - ph, w, ph);
    // The library's rail.
    let rail_w = if p.saved.section == Section::Library { if compact { RAIL_ICONS } else { RAIL_OPEN } } else { 0.0 };
    p.lay.rail = (0.0, BAR, rail_w, (h - BAR - ph).max(0.0));
    p.lay.views.clear();
    if rail_w > 0.0 {
        for i in 0..LIB_VIEWS.len() {
            let y = BAR + 8.0 + i as f32 * (VIEW_H + 2.0);
            p.lay.views.push((8.0, y, rail_w - 16.0, VIEW_H));
        }
    }
    p.lay.status = (8.0, BAR + 8.0 + LIB_VIEWS.len() as f32 * (VIEW_H + 2.0) + 8.0, (rail_w - 16.0).max(0.0), 36.0);
    let main_x = if rail_w > 0.0 { rail_w + 1.0 } else { 0.0 };
    let mut main = (main_x, BAR, (w - main_x).max(0.0), (h - BAR - ph).max(0.0));
    p.lay.queue = (0.0, 0.0, 0.0, 0.0);
    if p.queue_open && p.has_player() {
        if compact {
            p.lay.queue = (0.0, BAR, w, main.3);
        } else {
            let qw = 320.0_f32.min(w * 0.45);
            p.lay.queue = (w - qw, BAR, qw, main.3);
            main.2 = (main.2 - qw - 1.0).max(0.0);
        }
    }
    p.lay.main = main;
    p.lay.body = main;
    layout_blocks(p);
    let body = p.lay.body;
    p.scroll.layout(p.lay.content_h, body.3);
    bar::layout_queue(p);
}

fn layout_blocks(p: &mut Music) {
    let body = p.lay.body;
    let cw = (body.2 - 2.0 * PAD).max(1.0);
    let compact = p.lay.compact;
    let (cols, card_w) = media::grid(cw, if compact { 118.0 } else { 150.0 }, GAP);
    p.lay.cols = cols;
    p.lay.card_w = card_w;
    let (scols, sw) = media::shelf_columns(cw, if compact { 120.0 } else { 150.0 }, GAP);
    p.lay.shelf_cols = scols;
    p.lay.shelf_w = sw;
    p.lay.blocks.clear();
    p.lay.parts.clear();
    p.strips.resize_with(p.blocks.len(), ChipStrip::default);
    let x0 = body.0 + PAD;
    let mut y = 10.0;
    for (bi, b) in p.blocks.iter().enumerate() {
        let mut parts = Vec::new();
        let h = match b {
            Block::Chips(chips) => {
                // One row that never wraps: it scrolls sideways (LiteAura's `filterStrip`).
                let text = &p.text;
                p.strips[bi].layout(chips.iter().map(|c| chip_width(text, c)), cw);
                parts.push((x0, y, cw, data::CHIP_H));
                data::CHIP_H + 10.0
            }
            Block::Hero { items, .. } => {
                let hh = media::hero_height(cw);
                let labels = [t("plugin.music.action.listen"), t("plugin.music.home.mix")];
                let hp = media::hero_parts(&p.text, (x0, y, cw, hh), &labels, items.len());
                parts.push(hp.art);
                parts.extend(hp.actions);
                parts.extend(hp.dots);
                hh + 18.0
            }
            Block::Shelf { title, .. } => {
                let head = if title.is_empty() { 34.0 } else { SHELF_HEAD_H };
                head + media::card_height(sw) + 18.0
            }
            Block::Title(_) => TITLE_H,
            Block::Page { art, icon, acts, title, .. } => {
                let bare = art.is_empty() && icon.is_empty() && title.is_empty();
                if bare {
                    parts = page_buttons(&p.text, acts, x0, y + 4.0, cw, compact);
                    48.0
                } else if compact {
                    // The buttons go under the artwork.
                    let side = 96.0;
                    parts = page_buttons(&p.text, acts, x0, y + 6.0 + side + 12.0, cw, compact);
                    side + 22.0 + if acts.is_empty() { 0.0 } else { 48.0 }
                } else {
                    let side = 150.0;
                    let tx = x0 + side + 18.0;
                    parts = page_buttons(&p.text, acts, tx, y + side - 36.0, (x0 + cw - tx).max(40.0), compact);
                    side + 22.0
                }
            }
            Block::Grid { cards, .. } => {
                let rows = cards.len().div_ceil(cols);
                rows as f32 * (media::card_height(card_w) + 16.0) + 6.0
            }
            Block::Songs { list, .. } => list.len() as f32 * ROW_H + 8.0,
            Block::Folders(f) => f.len() as f32 * FOLDER_H + 8.0,
            Block::Status { busy, .. } => {
                if *busy {
                    110.0
                } else {
                    200.0
                }
            }
            Block::More => 56.0,
        };
        p.lay.blocks.push((y, h));
        p.lay.parts.push(parts);
        y += h;
    }
    p.lay.content_h = y + 12.0;
}

/// A chip's width: an icon alone makes a round-ended square, a menu chip
/// has a chevron after its label.
fn chip_width(text: &Text, c: &model::Chip) -> f32 {
    if c.label.is_empty() && c.icon.is_some() {
        return data::CHIP_H + 8.0;
    }
    data::chip_width(text, &chip_label(c), c.icon.is_some(), c.close)
}

fn chip_label(c: &model::Chip) -> std::borrow::Cow<'_, str> {
    if c.menu {
        format!("{} ▾", c.label).into()
    } else {
        c.label.as_str().into()
    }
}

/// The row of chip block `b` on screen.
pub fn strip_view(p: &Music, b: usize) -> R {
    p.lay.parts.get(b).and_then(|v| v.first()).map(|r| shift(p, *r)).unwrap_or_default()
}

/// A block's rect on screen.
pub fn block_rect(p: &Music, i: usize) -> R {
    let body = p.lay.body;
    let (y, h) = p.lay.blocks.get(i).copied().unwrap_or((0.0, 0.0));
    (body.0, body.1 + y - p.scroll.offset(), body.2, h)
}

fn shift(p: &Music, r: R) -> R {
    (r.0, r.1 + p.lay.body.1 - p.scroll.offset(), r.2, r.3)
}

/// The visible interactive items of the body, in screen coordinates.
pub fn body_items(p: &Music) -> Vec<(R, Hit)> {
    let body = p.lay.body;
    let mut out = Vec::new();
    let (top, bottom) = (body.1, body.1 + body.3);
    let x0 = body.0 + PAD;
    let cw = (body.2 - 2.0 * PAD).max(1.0);
    for (bi, b) in p.blocks.iter().enumerate() {
        let br = block_rect(p, bi);
        if br.1 > bottom || br.1 + br.3 < top {
            continue;
        }
        let b16 = bi as u16;
        let parts = &p.lay.parts[bi];
        match b {
            Block::Chips(_) => {
                let v = strip_view(p, bi);
                out.push((v, Hit::Strip(b16)));
                if let Some(s) = p.strips.get(bi) {
                    for (i, r) in s.visible(v) {
                        if let Some(r) = intersect(r, v) {
                            out.push((r, Hit::Chip(b16, i as u16)));
                        }
                    }
                }
            }
            Block::Hero { items, .. } => {
                let n_act = parts.len().saturating_sub(1 + if items.len() > 1 { items.len() } else { 0 });
                for (i, r) in parts.iter().enumerate().skip(1) {
                    let h = if i <= n_act { Hit::HeroAct(b16, (i - 1) as u8) } else { Hit::HeroDot(b16, (i - 1 - n_act) as u8) };
                    out.push((shift(p, *r), h));
                }
                if let Some(a) = parts.first() {
                    out.push((shift(p, *a), Hit::HeroAct(b16, 0)));
                }
            }
            Block::Shelf { title, cards, first, .. } => {
                let head = if title.is_empty() { 34.0 } else { SHELF_HEAD_H };
                let hr = (x0, br.1, cw, head);
                let sp = media::shelf_parts(hr, *first > 0, first + p.lay.shelf_cols < cards.len());
                if let Some(r) = sp.prev {
                    out.push((r, Hit::ShelfPrev(b16)));
                }
                if let Some(r) = sp.next {
                    out.push((r, Hit::ShelfNext(b16)));
                }
                let ch = media::card_height(p.lay.shelf_w);
                for (k, i) in (*first..cards.len()).take(p.lay.shelf_cols).enumerate() {
                    let r = (x0 + k as f32 * (p.lay.shelf_w + GAP), br.1 + head, p.lay.shelf_w, ch);
                    out.push((r, Hit::Card(b16, i as u32)));
                }
            }
            Block::Page { .. } => {
                for (i, r) in parts.iter().enumerate() {
                    out.push((shift(p, *r), Hit::PageAct(b16, i as u8)));
                }
            }
            Block::Grid { cards, .. } => {
                let (cols, w) = (p.lay.cols, p.lay.card_w);
                let ch = media::card_height(w) + 16.0;
                let first_row = (((top - br.1) / ch).floor().max(0.0)) as usize;
                let last_row = (((bottom - br.1) / ch).ceil().max(0.0)) as usize;
                for row in first_row..=last_row {
                    for c in 0..cols {
                        let i = row * cols + c;
                        if i >= cards.len() {
                            break;
                        }
                        let r = (x0 + c as f32 * (w + GAP), br.1 + 4.0 + row as f32 * ch, w, ch - 16.0);
                        out.push((r, Hit::Card(b16, i as u32)));
                    }
                }
            }
            Block::Songs { list, .. } => {
                let first = (((top - br.1) / ROW_H).floor().max(0.0)) as usize;
                let last = ((((bottom - br.1) / ROW_H).ceil().max(0.0)) as usize).min(list.len());
                for i in first..last {
                    let r = (x0 - 6.0, br.1 + i as f32 * ROW_H, cw + 12.0, ROW_H);
                    out.push((r, Hit::Row(b16, i as u32)));
                    let cy = r.1 + r.3 / 2.0;
                    out.push(((r.0 + r.2 - 36.0, cy - 17.0, 34.0, 34.0), Hit::RowMenu(b16, i as u32)));
                    out.push(((r.0 + r.2 - 72.0, cy - 17.0, 34.0, 34.0), Hit::RowFav(b16, i as u32)));
                }
            }
            Block::Folders(f) => {
                for i in 0..f.len() {
                    let r = (x0 - 6.0, br.1 + i as f32 * FOLDER_H, cw + 12.0, FOLDER_H - 2.0);
                    if r.1 + r.3 >= top && r.1 <= bottom {
                        out.push((r, Hit::Folder(b16, i as u32)));
                    }
                }
            }
            Block::More => {
                let w = Button::new(t("plugin.music.action.more"), ButtonKind::Secondary).width(&p.text);
                out.push(((x0 + (cw - w) / 2.0, br.1 + 10.0, w, 36.0), Hit::LoadMore));
            }
            _ => {}
        }
    }
    out
}

// ---------- painting ----------

pub fn paint(p: &mut Music, cv: &mut Canvas) {
    if p.w < 1.0 {
        return;
    }
    let th = theme::current();
    let mut hits = std::mem::take(&mut p.hits);
    hits.clear();
    let mut want: Vec<Key> = Vec::new();
    lite_ui::glass::fill_window(cv, th.color("palette.panel"));
    if p.now_open {
        bar::paint_now(p, cv, &mut hits, &mut want);
    } else {
        paint_bar(p, cv, &mut hits);
        paint_rail(p, cv, &mut hits);
        paint_body(p, cv, &mut hits, &mut want);
        bar::paint_queue(p, cv, &mut hits);
        bar::paint_player(p, cv, &mut hits, &mut want);
    }
    paint_dialogs(p, cv, &mut hits);
    if let Some((m, _)) = &p.menu {
        hits.push((m.area(), Hit::Modal));
        m.paint(cv, &mut p.text);
    }
    if p.top_bar.menu_open() {
        let acts = top_actions(p);
        let fx = &p.fx;
        p.top_bar.paint_menu_with(cv, &mut p.text, &acts, |_| 0.0, |cv, _, a, x, y, c| {
            let _ = fx;
            icon::draw(cv, a.icon(), x, y, 16.0, c);
            true
        });
    }
    if let Some(fc) = &mut p.chooser {
        hits.push(((0.0, 0.0, p.w, p.h), Hit::Modal));
        fc.paint(cv, &mut p.text);
    }
    p.toast.paint(cv, &mut p.text);
    p.hits = hits;
    ask_covers(p, want);
}

/// Asks for the covers missing from the view (once per new set).
fn ask_covers(p: &mut Music, want: Vec<Key>) {
    let Some(c) = &mut p.covers else { return };
    if want.is_empty() {
        return;
    }
    let mut h = lite_ui::icon::Stable::new();
    for k in &want {
        h = h.bytes(k.0.as_bytes()).num(k.1 as u64);
    }
    let key = h.finish();
    if key == p.wanted {
        return;
    }
    p.wanted = key;
    c.want(want);
}

/// The cover pixmap of `url` at `side` px, or a note that it is wanted.
pub fn cover(covers: &mut Option<covers::Covers>, want: &mut Vec<Key>, url: &str, side: f32, shape: Shape) -> Option<std::rc::Rc<lite_ui::tiny_skia::Pixmap>> {
    let src = covers::source_of(url)?;
    // At the device size of the surface being painted: sharp on HiDPI.
    let k = lite_ui::canvas::paint_scale();
    let logical = side.round().max(1.0);
    let side = (logical * k).round() as u32;
    let key: Key = (src, side, (shape.radius(logical) * k).round() as u32);
    let c = covers.as_mut()?;
    match c.get(&key) {
        Some(pm) => Some(pm),
        None => {
            if !c.missing(&key) {
                want.push(key);
            }
            None
        }
    }
}

fn paint_bar(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let th = theme::current();
    let b = p.lay.bar;
    // The bar's hits go in on every paint, also one that redraws another area
    // only: a paint rebuilds the whole list (else a click on a section after a
    // repaint of the body would find nothing there).
    if let Some(r) = p.lay.back {
        hits.push((r, Hit::Back));
    }
    for i in 0..SECTIONS.len() {
        hits.push((p.lay.sections[i], Hit::Section(i as u8)));
    }
    hits.push((p.lay.search, Hit::Search));
    if let Some(c) = field::search_parts(p.lay.search, !p.search.is_empty()).clear {
        hits.push((c, Hit::SearchClear));
    }
    for pl in &p.top_bar.placed {
        hits.push((pl.rect, Hit::Act(pl.id)));
    }
    if let Some(r) = p.top_bar.more {
        hits.push((r, Hit::More));
    }
    if !cv.visible(b.0, b.1, b.2, b.3) {
        return;
    }
    fill_rect(cv, 0.0, BAR - 1.0, p.w, 1.0, th.color("control.separator"));
    if let Some(r) = p.lay.back {
        widgets::highlight(cv, r, r.3 / 2.0, 0.10, p.fx.get(Hit::Back));
        icon::draw(cv, "ui/arrow-left", r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 18.0, th.color("palette.text"));
    }
    for (i, (s, ic_name, key)) in SECTIONS.iter().enumerate() {
        let r = p.lay.sections[i];
        let on = *s == p.saved.section;
        let hover = p.fx.get(Hit::Section(i as u8));
        let radius = r.3 / 2.0;
        if on {
            fill_rrect(cv, r.0, r.1, r.2, r.3, radius, selected_fill());
        } else {
            widgets::highlight(cv, r, radius, 0.07, hover);
        }
        let c = if on { th.color("palette.accent") } else { th.color("palette.muted") };
        if p.lay.compact {
            icon::draw(cv, ic_name, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 18.0, c);
        } else {
            icon::draw(cv, ic_name, r.0 + 19.0, r.1 + r.3 / 2.0, 16.0, c);
            let fg = if on { th.color("palette.text") } else { th.color("palette.muted") };
            p.text.draw(cv, t(key), r.0 + 34.0, baseline(r, 13.5), 13.5, Weight::Medium, fg);
        }
    }
    let s = p.lay.search;
    let placeholder = match p.saved.section {
        Section::Radio => t("plugin.music.search.radio"),
        Section::Discover => t("plugin.music.search.discover"),
        _ => t("plugin.music.search.library"),
    };
    field::search_bar(cv, &mut p.text, s, &p.search, placeholder, p.fx.get(Hit::Search), p.fx.get(Hit::SearchClear));
    let acts = top_actions(p);
    let fx = &p.fx;
    p.top_bar.paint_with(cv, &mut p.text, &acts, |a| fx.get(Hit::Act(a)), fx.get(Hit::More), |cv, _, a, x, y, c| {
        icon::draw(cv, a.icon(), x, y, 19.0, c);
        true
    });
}

fn paint_rail(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let th = theme::current();
    let r = p.lay.rail;
    if r.2 >= 1.0 {
        for i in 0..LIB_VIEWS.len() {
            hits.push((p.lay.views[i], Hit::LibView(i as u8)));
        }
    }
    if r.2 < 1.0 || !cv.visible(r.0, r.1, r.2 + 1.0, r.3) {
        return;
    }
    fill_rect(cv, r.0 + r.2, r.1, 1.0, r.3, th.color("control.separator"));
    let active = if p.trail.is_empty() && p.query.is_empty() { Some(p.saved.lib) } else { None };
    for (i, (v, ic_name, key)) in LIB_VIEWS.iter().enumerate() {
        let r = p.lay.views[i];
        let on = Some(*v) == active;
        let hover = p.fx.get(Hit::LibView(i as u8));
        if p.lay.compact {
            let radius = th.num("style.control_radius").min(r.3 / 2.0);
            if on {
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, selected_fill());
            } else {
                widgets::highlight(cv, r, radius, 0.07, hover);
            }
            let c = if on { th.color("palette.accent") } else { th.color("palette.muted") };
            icon::draw(cv, ic_name, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 18.0, c);
        } else {
            let label = p.text.fit(t(key), 13.5, Weight::Medium, r.2 - 46.0);
            let fg = nav_row(cv, &mut p.text, r, &label, "", Tone::Neutral, on, hover);
            icon::draw(cv, ic_name, r.0 + NAV_ICON_X, r.1 + r.3 / 2.0, 16.0, if on { th.color("palette.accent") } else { fg });
        }
    }
    // The scan's progress under the views (a spinner alone when compact).
    let s = &p.scan;
    let r = p.lay.status;
    if s.running && cv.visible(r.0, r.1, r.2, r.3) {
        let muted = th.color("palette.muted");
        let angle = s.done as f32 * 0.6;
        if p.lay.compact {
            feedback::spinner(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 16.0, angle, muted);
        } else {
            let label = if s.total > 0 { i18n::tf("plugin.music.scan.progress", &[("done", &s.done.to_string()), ("total", &s.total.to_string())]) } else { t("plugin.music.scan.running").to_string() };
            feedback::spinner(cv, r.0 + 12.0, r.1 + r.3 / 2.0, 14.0, angle, muted);
            p.text.draw_fit(cv, &label, r.0 + 28.0, baseline(r, 12.0), 12.0, Weight::Regular, muted, r.2 - 30.0);
        }
    }
}

fn paint_body(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Key>) {
    let body = p.lay.body;
    if body.2 < 1.0 || body.3 < 1.0 {
        return;
    }
    let items = body_items(p);
    for (r, h) in &items {
        if let Some(c) = intersect(*r, body) {
            hits.push((c, *h));
        }
    }
    // The covers of the cards and the hero in view (asked for even when this
    // paint only redraws another area).
    let mut arts: Vec<(Hit, std::rc::Rc<lite_ui::tiny_skia::Pixmap>)> = Vec::new();
    for (r, h) in &items {
        let (url, shape, side) = match *h {
            Hit::Card(b, i) => match &p.blocks[b as usize] {
                Block::Shelf { cards, shape, .. } | Block::Grid { cards, shape } => (cards[i as usize].art.clone(), *shape, r.2),
                _ => continue,
            },
            _ => continue,
        };
        if url.is_empty() {
            continue;
        }
        if let Some(pm) = cover(&mut p.covers, want, &url, side, shape) {
            arts.push((*h, pm));
        }
    }
    let mut block_art: Vec<(usize, std::rc::Rc<lite_ui::tiny_skia::Pixmap>)> = Vec::new();
    for (bi, b) in p.blocks.iter().enumerate() {
        let br = block_rect(p, bi);
        if br.1 > body.1 + body.3 || br.1 + br.3 < body.1 {
            continue;
        }
        let (url, side, shape) = match b {
            Block::Hero { items, .. } => {
                let Some(a) = p.lay.parts[bi].first() else { continue };
                (items.get(p.hero.min(items.len().saturating_sub(1))).map(|i| i.0.clone()).unwrap_or_default(), a.2, Shape::Square)
            }
            Block::Page { art, shape, .. } => (art.clone(), if p.lay.compact { 96.0 } else { 150.0 }, *shape),
            _ => continue,
        };
        if !url.is_empty() {
            if let Some(pm) = cover(&mut p.covers, want, &url, side, shape) {
                block_art.push((bi, pm));
            }
        }
    }
    let p2 = &mut *p;
    clipped(cv, body, |cv| {
        paint_blocks(p2, cv, &items, &arts, &block_art);
    });
    if p.scroll.scrolls() {
        p.scroll.paint_bar(cv, body);
    }
}

fn paint_blocks(p: &mut Music, cv: &mut Canvas, items: &[(R, Hit)], arts: &[(Hit, std::rc::Rc<lite_ui::tiny_skia::Pixmap>)], block_art: &[(usize, std::rc::Rc<lite_ui::tiny_skia::Pixmap>)]) {
    let th = theme::current();
    let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
    let body = p.lay.body;
    let x0 = body.0 + PAD;
    let cw = (body.2 - 2.0 * PAD).max(1.0);
    // Static parts of the blocks.
    for (bi, b) in p.blocks.iter().enumerate() {
        let br = block_rect(p, bi);
        if !cv.visible(br.0, br.1, br.2, br.3) {
            continue;
        }
        let art = block_art.iter().find(|(i, _)| *i == bi).map(|(_, pm)| pm.clone());
        match b {
            Block::Title(s) => {
                p.text.draw_fit(cv, s, x0, (br.1 + 26.0).round(), 16.0, Weight::Medium, fg, cw);
            }
            Block::Chips(chips) => {
                let v = strip_view(p, bi);
                let (Some(strip), text, fx) = (p.strips.get(bi), &mut p.text, &p.fx) else { continue };
                let b16 = bi as u16;
                clipped(cv, v, |cv| {
                    for (i, r) in strip.visible(v) {
                        paint_chip(cv, text, r, &chips[i], fx.get(Hit::Chip(b16, i as u16)));
                    }
                    strip.paint_fades(cv, v, th.color("palette.panel"));
                });
            }
            Block::Shelf { title, cards, first, .. } => {
                let head = if title.is_empty() { 34.0 } else { SHELF_HEAD_H };
                let hr = (x0, br.1, cw, head);
                let can = (*first > 0, first + p.lay.shelf_cols < cards.len());
                let sp = media::shelf_parts(hr, can.0, can.1);
                let b16 = bi as u16;
                media::shelf_head(cv, &mut p.text, hr, title, &sp, can, [p.fx.get(Hit::ShelfPrev(b16)), p.fx.get(Hit::ShelfNext(b16))]);
            }
            Block::Hero { items, .. } => {
                let parts = &p.lay.parts[bi];
                let n = items.len();
                if n == 0 {
                    continue;
                }
                let shown = p.hero.min(n - 1);
                let (_, item) = &items[shown];
                let hh = media::hero_height(cw);
                let r = (x0, br.1 + 4.0, cw, hh);
                let n_dots = if n > 1 { n } else { 0 };
                let n_act = parts.len().saturating_sub(1 + n_dots);
                let hp = media::HeroParts {
                    art: shift(p, parts[0]),
                    text_x: parts[0].0 + parts[0].2 + if cw < 520.0 { 14.0 } else { 22.0 },
                    actions: parts[1..1 + n_act].iter().map(|r| shift(p, *r)).collect(),
                    dots: parts[1 + n_act..].iter().map(|r| shift(p, *r)).collect(),
                };
                let labels = [t("plugin.music.action.listen"), t("plugin.music.home.mix")];
                let b16 = bi as u16;
                let fx = &p.fx;
                let item: HeroItem = item.clone();
                media::hero(cv, &mut p.text, r, &hp, art.as_deref(), "ui/music", &item, &labels, shown, |i| fx.get(Hit::HeroAct(b16, i as u8)));
            }
            Block::Page { icon: icon_name, title, meta, shape, acts, .. } => {
                if title.is_empty() && icon_name.is_empty() {
                    // A bare button row.
                } else {
                    let side = if p.lay.compact { 96.0 } else { 150.0 };
                    let a = (x0, br.1 + 6.0, side, side);
                    media::artwork(cv, a, art.as_deref(), icon_name, *shape);
                    let tx = x0 + side + 18.0;
                    let room = (x0 + cw - tx).max(10.0);
                    let big = if p.lay.compact { 18.0 } else { 24.0 };
                    p.text.draw_fit(cv, title, tx, (a.1 + 10.0 + big).round(), big, Weight::Medium, fg, room);
                    p.text.draw_fit(cv, meta, tx, (a.1 + 22.0 + big + 14.0).round(), 13.0, Weight::Regular, muted, room);
                }
                let _ = acts;
            }
            Block::Status { icon: ic_name, title, body: text, busy } => {
                let cx = x0 + cw / 2.0;
                if *busy {
                    feedback::spinner(cv, cx, br.1 + 50.0, 22.0, 0.0, muted);
                } else {
                    icon::draw(cv, ic_name, cx, br.1 + 50.0, 34.0, th.color("palette.faint"));
                    let tt = p.text.fit(title, 16.0, Weight::Medium, cw);
                    p.text.draw_center(cv, &tt, cx, br.1 + 100.0, 16.0, Weight::Medium, fg);
                    let bb = p.text.fit(text, 13.0, Weight::Regular, cw);
                    p.text.draw_center(cv, &bb, cx, br.1 + 124.0, 13.0, Weight::Regular, muted);
                }
            }
            _ => {}
        }
    }
    // The interactive items.
    let playing_id = p.ps.track_id.clone();
    let playing_station = if p.ps.kind == "station" { p.ps.stationuuid.clone() } else { String::new() };
    let playing_album = if p.ps.kind == "track" { (p.ps.album.clone(), p.ps.artist.clone()) } else { (String::new(), String::new()) };
    for (r, h) in items {
        if !cv.visible(r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 8.0) {
            continue;
        }
        let hover = p.fx.get(*h);
        match *h {
            Hit::Card(b, i) => {
                let (cards, shape) = match &p.blocks[b as usize] {
                    Block::Shelf { cards, shape, .. } | Block::Grid { cards, shape } => (cards, *shape),
                    _ => continue,
                };
                let c = &cards[i as usize];
                let art = arts.iter().find(|(hh, _)| hh == h).map(|(_, pm)| pm.clone());
                let current = match c.kind {
                    CardKind::Station => !playing_station.is_empty() && c.key == playing_station,
                    CardKind::Album => !playing_album.0.is_empty() && c.key == playing_album.0,
                    _ => false,
                };
                let shape = if c.kind == CardKind::Station { Shape::Round } else { shape };
                media::card(cv, &mut p.text, *r, art.as_deref(), c.icon(), &c.title, &c.sub, shape, current, hover);
                if c.kind == CardKind::Station && p.fav_stations.contains(&c.key) {
                    let a = media::art_rect(*r);
                    icon::draw(cv, "ui/star", a.0 + a.2 - 12.0, a.1 + 12.0, 14.0, accent);
                }
            }
            Hit::PageAct(b, i) => {
                if let Some(Block::Page { acts, .. }) = p.blocks.get(b as usize) {
                    if let Some(a) = acts.get(i as usize) {
                        if r.2 <= 36.0 {
                            widgets::highlight(cv, *r, r.3 / 2.0, 0.10, hover);
                            icon::draw(cv, a.icon(), r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 18.0, if a.danger() { th.color("palette.danger") } else { fg });
                        } else {
                            let kind = if i == 0 { ButtonKind::Primary } else if a.danger() { ButtonKind::Danger } else { ButtonKind::Secondary };
                            Button::new(a.label(), kind).paint(cv, &mut p.text, *r, hover);
                        }
                    }
                }
            }
            Hit::Row(b, i) => {
                let Some(Block::Songs { list, .. }) = p.blocks.get(b as usize) else { continue };
                let s = &list[i as usize];
                let row_hover = hover.max(p.fx.get(Hit::RowFav(b, i)) * 0.5).max(p.fx.get(Hit::RowMenu(b, i)) * 0.5);
                let current = !s.discover && s.id == playing_id && p.ps.kind == "track";
                if current {
                    fill_rrect(cv, r.0, r.1 + 2.0, r.2, r.3 - 4.0, 8.0, selected_fill());
                } else {
                    data::row_hover(cv, (r.0, r.1 + 2.0, r.2, r.3 - 4.0), row_hover);
                }
                let cy = r.1 + r.3 / 2.0;
                let num_x = r.0 + 22.0;
                if current {
                    icon::draw(cv, if p.ps.playing() { "ui/volume" } else { "ui/pause" }, num_x, cy, 15.0, accent);
                } else {
                    p.text.draw_center(cv, &(i + 1).to_string(), num_x, baseline(*r, 12.0), 12.0, Weight::Regular, muted);
                }
                let tx = r.0 + 46.0;
                let dur_w = 52.0;
                let right = r.0 + r.2 - 76.0 - dur_w;
                let room = (right - tx - 8.0).max(20.0);
                let title_c = if current { accent } else { fg };
                p.text.draw_fit(cv, &s.title, tx, (cy - 3.0).round(), 13.5, Weight::Medium, title_c, room);
                let sub = if s.album.is_empty() || p.lay.compact { s.artist.clone() } else if s.artist.is_empty() { s.album.clone() } else { format!("{} · {}", s.artist, s.album) };
                p.text.draw_fit(cv, &sub, tx, (cy + 15.0).round(), 12.0, Weight::Regular, muted, room);
                if s.dur_ms > 0 {
                    p.text.draw_right(cv, &model::clock(s.dur_ms as f64 / 1000.0), right + dur_w, baseline(*r, 12.0), 12.0, Weight::Regular, muted);
                }
                let fav_hover = p.fx.get(Hit::RowFav(b, i));
                let menu_hover = p.fx.get(Hit::RowMenu(b, i));
                let fr = (r.0 + r.2 - 72.0, cy - 17.0, 34.0, 34.0);
                widgets::highlight(cv, fr, 17.0, 0.10, fav_hover);
                let star_c = if s.fav { accent } else { with_alpha(muted, if row_hover > 0.0 || fav_hover > 0.0 { 1.0 } else { 0.45 }) };
                icon::draw(cv, "ui/star", fr.0 + 17.0, cy, 16.0, star_c);
                let mr = (r.0 + r.2 - 36.0, cy - 17.0, 34.0, 34.0);
                widgets::highlight(cv, mr, 17.0, 0.10, menu_hover);
                icon::draw(cv, "ui/more", mr.0 + 17.0, cy, 16.0, muted);
            }
            Hit::Folder(b, i) => {
                let Some(Block::Folders(f)) = p.blocks.get(b as usize) else { continue };
                let (_, name, n) = &f[i as usize];
                data::row_hover(cv, *r, hover);
                let cy = r.1 + r.3 / 2.0;
                icon::draw(cv, "ui/folder", r.0 + 22.0, cy, 18.0, accent);
                let end = p.text.draw_fit(cv, name, r.0 + 46.0, baseline(*r, 13.5), 13.5, Weight::Medium, fg, r.2 - 160.0);
                if *n >= 0 {
                    p.text.draw(cv, &model::plural("plugin.music.meta.tracks", *n), end + 10.0, baseline(*r, 12.0), 12.0, Weight::Regular, muted);
                }
                icon::draw(cv, "ui/chevron-right", r.0 + r.2 - 18.0, cy, 16.0, muted);
            }
            Hit::LoadMore => {
                Button::new(t("plugin.music.action.more"), ButtonKind::Secondary).paint(cv, &mut p.text, *r, hover);
            }
            _ => {}
        }
    }
}

/// A chip of a row or of the filters dialog.
fn paint_chip(cv: &mut Canvas, text: &mut Text, r: R, c: &model::Chip, hover: f32) {
    let close = c.close.then_some(0.0);
    if c.label.is_empty() {
        data::chip(cv, text, r, "", None, c.on, hover, None);
        if let Some(draw) = c.icon {
            let th = theme::current();
            draw(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 15.0, if c.on { th.color("palette.accent") } else { th.color("palette.text") });
        }
    } else {
        data::chip(cv, text, r, &chip_label(c), c.icon, c.on, hover, close);
    }
}

// ---------- dialogs ----------

/// Lays out the filters dialog: the groups' titles and wrapping chips, in a
/// dialog, or a sheet in a narrow window.
pub fn place_filters(text: &Text, win: (f32, f32), f: &mut Filters) {
    let compact = is_compact(win.0);
    let w = if compact { Sheet::body_width(win.0) } else { Modal::body_width(win.0, false) };
    f.titles.clear();
    f.chips.clear();
    let mut y = 0.0;
    for (k, g) in f.groups.iter().enumerate() {
        if k > 0 {
            y += 14.0;
        }
        f.titles.push(y + 12.0);
        y += 24.0;
        let mut rects = Vec::new();
        y = data::flow(g.chips.iter().map(|c| chip_width(text, c)), 0.0, y, w, data::CHIP_H, 6.0, &mut rects);
        f.chips.push(rects);
    }
    let content = y + 4.0;
    f.surface = if compact { FilterSurface::Sheet(Sheet::place(win, content)) } else { FilterSurface::Modal(Modal::place(win, false, content)) };
    let view = f.surface.body().3;
    f.scroll.layout(content, view);
}

/// A chip of the filters dialog on screen (it may lie outside the body).
pub fn filter_chip_rect(f: &Filters, g: usize, i: usize) -> R {
    let b = f.surface.body();
    let r = f.chips[g][i];
    (b.0 + r.0, b.1 + r.1 - f.scroll.offset(), r.2, r.3)
}

pub fn place_settings(text: &Text, win: (f32, f32), s: &mut Settings) {
    let bw = Modal::body_width(win.0, true);
    let h = 22.0 + s.folders.len() as f32 * FOLDER_ROW + 8.0 + 36.0 + 18.0 + s.online_row.layout(text, bw) + 18.0 + 22.0 + 40.0 + 8.0 + 36.0 + 8.0;
    s.modal = Modal::place(win, true, h);
}

/// Where the settings' parts are (from the body's top).
pub struct SettingsParts {
    pub rows: Vec<R>,
    pub add: R,
    pub online: R,
    pub field: R,
    pub save: R,
}

pub fn settings_parts(text: &Text, s: &Settings) -> SettingsParts {
    let m = s.modal;
    let (x, w) = (m.body.0, m.body.2);
    let mut y = m.body.1 + 22.0;
    let mut rows = Vec::new();
    for _ in &s.folders {
        rows.push((x, y, w, FOLDER_ROW));
        y += FOLDER_ROW;
    }
    y += 8.0;
    let aw = Button::new(t("plugin.music.settings.add"), ButtonKind::Secondary).width(text);
    let add = (x, y, aw, 36.0);
    y += 36.0 + 18.0;
    let online = (x, y, w, s.online_row.h);
    y += s.online_row.h + 18.0 + 22.0;
    let field = (x, y, w, 40.0);
    y += 48.0;
    let sw = Button::new(t("plugin.music.settings.jamendoSave"), ButtonKind::Secondary).width(text);
    let save = (x, y, sw, 36.0);
    SettingsParts { rows, add, online, field, save }
}

fn paint_dialogs(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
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
        Some(Dialog::Filters(f)) => {
            hits.push(((0.0, 0.0, win.0, win.1), Hit::Dlg(DHit::Outside)));
            hits.push((f.surface.card(), Hit::Modal));
            match &f.surface {
                FilterSurface::Modal(m) => {
                    m.paint(cv, &mut p.text, win, t("plugin.music.filters"), hv(DHit::Close));
                    hits.push((m.close, Hit::Dlg(DHit::Close)));
                }
                FilterSurface::Sheet(s) => s.paint(cv, win),
            }
            let body = f.surface.body();
            for (g, rects) in f.chips.iter().enumerate() {
                for i in 0..rects.len() {
                    if let Some(r) = intersect(filter_chip_rect(f, g, i), body) {
                        hits.push((r, Hit::Dlg(DHit::FilterChip(g as u8, i as u8))));
                    }
                }
            }
            let text = &mut p.text;
            clipped(cv, body, |cv| {
                let top = body.1 - f.scroll.offset();
                for (g, grp) in f.groups.iter().enumerate() {
                    editorial::eyebrow(cv, text, body.0, (top + f.titles[g]).round(), &grp.title.to_uppercase(), None);
                    for (i, c) in grp.chips.iter().enumerate() {
                        paint_chip(cv, text, filter_chip_rect(f, g, i), c, hv(DHit::FilterChip(g as u8, i as u8)));
                    }
                }
            });
            f.scroll.paint_bar(cv, body);
        }
        Some(Dialog::Settings(s)) => {
            hits.push(((0.0, 0.0, win.0, win.1), Hit::Modal));
            let th = theme::current();
            let m = s.modal;
            m.paint(cv, &mut p.text, win, t("plugin.music.settings.page"), hv(DHit::Close));
            hits.push((m.close, Hit::Dlg(DHit::Close)));
            let parts = settings_parts(&p.text, s);
            let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
            for (i, r) in parts.rows.iter().enumerate() {
                hits.push(((r.0 + r.2 - 36.0, r.1 + 4.0, 36.0, 36.0), Hit::Dlg(DHit::FolderRemove(i as u16))));
            }
            hits.push((parts.add, Hit::Dlg(DHit::AddFolder)));
            hits.push((parts.online, Hit::Dlg(DHit::Online)));
            hits.push((parts.field, Hit::Dlg(DHit::JamendoField)));
            hits.push((parts.save, Hit::Dlg(DHit::JamendoSave)));
            let text = &mut p.text;
            clipped(cv, m.body, |cv| {
                let (x, w) = (m.body.0, m.body.2);
                field::label(cv, text, x, m.body.1, w, t("plugin.music.settings.title"));
                for (i, (f, r)) in s.folders.iter().zip(parts.rows.iter()).enumerate() {
                    icon::draw(cv, "ui/folder", x + 10.0, r.1 + r.3 / 2.0, 16.0, muted);
                    let end = text.draw_fit(cv, &f.display, x + 28.0, baseline(*r, 13.5), 13.5, Weight::Medium, fg, w - 120.0);
                    if f.missing {
                        text.draw(cv, t("plugin.music.settings.missing"), end + 10.0, baseline(*r, 12.0), 12.0, Weight::Regular, th.color("palette.danger"));
                    }
                    let rr = (r.0 + r.2 - 36.0, r.1 + 4.0, 36.0, 36.0);
                    widgets::highlight(cv, rr, 18.0, 0.10, hv(DHit::FolderRemove(i as u16)));
                    icon::draw(cv, "ui/close", rr.0 + 18.0, rr.1 + 18.0, 15.0, muted);
                }
                Button::new(t("plugin.music.settings.add"), ButtonKind::Secondary).paint(cv, text, parts.add, hv(DHit::AddFolder));
                s.online_row.paint(cv, text, parts.online, if s.online { 1.0 } else { 0.0 }, hv(DHit::Online));
                field::label(cv, text, x, parts.field.1 - 22.0, w, "Jamendo");
                s.jamendo.paint(cv, text, parts.field, 14.0, t("plugin.music.settings.jamendoPlaceholder"));
                Button::new(t("plugin.music.settings.jamendoSave"), ButtonKind::Secondary).paint(cv, text, parts.save, hv(DHit::JamendoSave));
                let hint = text.fit(t("plugin.music.settings.jamendoHint"), 12.0, Weight::Regular, w - parts.save.2 - 12.0);
                text.draw(cv, &hint, parts.save.0 + parts.save.2 + 12.0, baseline(parts.save, 12.0), 12.0, Weight::Regular, muted);
            });
        }
        None => {}
    }
}
