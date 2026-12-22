//! Layout and painting of the window. Painting reads the layout made in
//! `layout` and draws only what is in view: the blocks of the scrolled range
//! (a long grid paints its visible rows only, found by index), and the
//! pictures missing from that range are asked for once. While a video plays,
//! the page is the player's (`player.rs`): its header, the black stage under
//! the picture's subsurface and its control bar.

use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_rect, fill_rrect};
use lite_ui::compact::{is_compact, Action};
use lite_ui::data::{self, nav_row, selected_fill, NAV_ICON_X};
use lite_ui::feedback::{self, Tone};
use lite_ui::field::{self, SEARCH_H};
use lite_ui::geom::R;
use lite_ui::media::{self, HeroItem, Shape, SHELF_HEAD_H};
use lite_ui::overlay::Modal;
use lite_ui::{i18n, icon, icons, theme, widgets, Canvas, Text, Weight};

use crate::art::{self, Key};
use crate::model::{self, Block};
use crate::{t, Act, DHit, Dialog, Hit, Section, Settings, ToolState, Videos, BAR, LIB_VIEWS, PAD, RAIL_ICONS, RAIL_OPEN, SECTIONS};

pub const FOLDER_H: f32 = 48.0;
const VIEW_H: f32 = 36.0;
const TITLE_H: f32 = 40.0;
const GAP: f32 = 14.0;
const FOLDER_ROW: f32 = 44.0;
/// Video pictures are 16:9.
pub const SHAPE: Shape = Shape::Wide;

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

fn ic(a: Act) -> Action<'static, Act> {
    Action::icon(a, icons::more, a.label())
}

pub fn top_actions(p: &Videos) -> Vec<Action<'static, Act>> {
    let mut v = Vec::new();
    if p.saved.section == Section::Library {
        v.push(ic(Act::Rescan));
    }
    if p.saved.section == Section::Lists {
        v.push(ic(Act::NewList));
    }
    v.push(ic(Act::OpenFiles));
    v.push(ic(Act::Settings));
    v
}

/// The buttons of a page head (Play, Rename, Delete): their rects in a row.
pub fn page_buttons(text: &Text, acts: &[Act], x: f32, y: f32, room: f32, compact: bool) -> Vec<R> {
    let mut out = Vec::new();
    let mut bx = x;
    for (i, a) in acts.iter().enumerate() {
        let kind = if i == 0 { ButtonKind::Primary } else { ButtonKind::Secondary };
        // Past the first, buttons are icons (always in a compact window).
        let w = if i >= 1 || compact && i >= 1 { 36.0 } else { Button::new(a.label(), kind).width(text) };
        if bx + w > x + room && !out.is_empty() {
            break;
        }
        out.push((bx, y, w, 36.0));
        bx += w + 8.0;
    }
    out
}

// ---------- layout ----------

pub fn layout(p: &mut Videos, full: bool) {
    let (w, h) = (p.w, p.h);
    if w < 1.0 {
        return;
    }
    let compact = is_compact(w);
    p.lay.compact = compact;
    if p.playing_page() {
        p.player.layout(&p.text, w, h, full);
        return;
    }
    p.player.lay = Default::default();
    p.lay.bar = (0.0, 0.0, w, BAR);
    // The window controls (lite-ui's chrome), Back, the sections, the search, the tools.
    let mut x = lite_ui::chrome::INSET - 4.0;
    p.lay.back = None;
    if !p.trail.is_empty() || !p.query.is_empty() {
        p.lay.back = Some((x, ((BAR - 36.0) / 2.0).round(), 36.0, 36.0));
        x += 40.0;
    }
    p.lay.sections.clear();
    // A phone's bar has no room for a search to type in: while it is used it
    // takes the sections' place.
    let search_wide = compact && (p.search.focused || !p.search.is_empty());
    for (_, _, key) in SECTIONS.iter() {
        if search_wide {
            p.lay.sections.push((0.0, 0.0, 0.0, 0.0));
            continue;
        }
        let sw = if compact { 38.0 } else { (p.text.width(t(key), 13.5, Weight::Medium) + 46.0).ceil() };
        p.lay.sections.push((x, ((BAR - 36.0) / 2.0).round(), sw, 36.0));
        x += sw + 2.0;
    }
    if !search_wide {
        x += 8.0;
    }
    let acts = top_actions(p);
    let tools_w = if compact { 40.0 } else { acts.len() as f32 * 40.0 };
    let tags = model::takes_tags(p);
    let tag_w = if tags { lite_ui::pinned::BUTTON + 2.0 } else { 0.0 };
    let search_w = (w - x - tools_w - tag_w - 16.0).clamp(if compact { 40.0 } else { 80.0 }, 360.0);
    p.tags.button = if tags { (x + search_w + 2.0, ((BAR - 34.0) / 2.0).round(), lite_ui::pinned::BUTTON, 34.0) } else { Default::default() };
    p.lay.search = (x, ((BAR - SEARCH_H) / 2.0).round(), search_w, SEARCH_H);
    let tx = x + search_w + tag_w + 8.0;
    p.top_bar.layout(&p.text, &acts, (tx, ((BAR - 36.0) / 2.0).round(), (w - 8.0 - tx).max(0.0), 36.0), compact);
    // The library's rail.
    let rail_w = if p.saved.section == Section::Library { if compact { RAIL_ICONS } else { RAIL_OPEN } } else { 0.0 };
    p.lay.rail = (0.0, BAR, rail_w, (h - BAR).max(0.0));
    p.lay.views.clear();
    if rail_w > 0.0 {
        for i in 0..LIB_VIEWS.len() {
            let y = BAR + 8.0 + i as f32 * (VIEW_H + 2.0);
            p.lay.views.push((8.0, y, rail_w - 16.0, VIEW_H));
        }
    }
    p.lay.status = (8.0, BAR + 8.0 + LIB_VIEWS.len() as f32 * (VIEW_H + 2.0) + 8.0, (rail_w - 16.0).max(0.0), 36.0);
    let main_x = if rail_w > 0.0 { rail_w + 1.0 } else { 0.0 };
    p.lay.body = (main_x, BAR, (w - main_x).max(0.0), (h - BAR).max(0.0));
    layout_blocks(p, tags);
    let body = p.lay.body;
    p.scroll.layout(p.lay.content_h, body.3);
}

fn layout_blocks(p: &mut Videos, tags: bool) {
    let body = p.lay.body;
    let cw = (body.2 - 2.0 * PAD).max(1.0);
    let compact = p.lay.compact;
    let (cols, card_w) = media::grid(cw, if compact { 150.0 } else { 210.0 }, GAP);
    p.lay.cols = cols;
    p.lay.card_w = card_w;
    let (scols, sw) = media::shelf_columns(cw, if compact { 160.0 } else { 220.0 }, GAP);
    p.lay.shelf_cols = scols;
    p.lay.shelf_w = sw;
    p.lay.blocks.clear();
    p.lay.parts.clear();
    p.strips.resize_with(p.blocks.len(), Default::default);
    let x0 = body.0 + PAD;
    let mut y = 10.0;
    // The tags in use and the pinned ones: one line, beside the source when it
    // is there and leaves room, else on top.
    let active = if tags { model::active_tags(p) } else { Vec::new() };
    p.tags.set_active(active);
    let tags_h = if tags { p.tags.row_h() } else { 0.0 };
    let source_w = match p.blocks.first() {
        Some(Block::Chips(c)) => c.iter().map(|c| chip_width(&p.text, c) + 6.0).sum::<f32>() + 6.0,
        _ => 0.0,
    };
    let beside = source_w > 0.0 && cw - source_w >= 160.0;
    if tags && beside {
        p.tags.place(&p.text, (x0 + source_w, y, cw - source_w, tags_h));
    } else {
        p.tags.place(&p.text, (x0, y, if tags { cw } else { 0.0 }, tags_h));
        y += tags_h;
    }
    p.lay.tags_y = y - if beside { 0.0 } else { tags_h };
    for (bi, b) in p.blocks.iter().enumerate() {
        let mut parts = Vec::new();
        let h = match b {
            Block::Chips(chips) => {
                let text = &p.text;
                p.strips[bi].layout(chips.iter().map(|c| chip_width(text, c)), cw);
                parts.push((x0, y, cw, data::CHIP_H));
                data::CHIP_H + 10.0
            }
            Block::Hero { items, .. } => {
                let hh = media::hero_height(cw);
                let labels = hero_labels();
                let hp = media::hero_parts_for(&p.text, (x0, y, cw, hh), &labels, items.len(), SHAPE);
                parts.push(hp.art);
                parts.extend(hp.actions);
                if items.len() > 1 {
                    parts.extend(hp.dots);
                }
                hh + 18.0
            }
            Block::Shelf { title, .. } => {
                let head = if title.is_empty() { 34.0 } else { SHELF_HEAD_H };
                head + media::card_height_for(sw, SHAPE) + 18.0
            }
            Block::Title(_) => TITLE_H,
            Block::Page { acts, .. } => {
                let big = if compact { 18.0 } else { 24.0 };
                let top = big + 30.0;
                parts = page_buttons(&p.text, acts, x0, y + top, cw, compact);
                top + if acts.is_empty() { 8.0 } else { 52.0 }
            }
            Block::Grid { cards } => {
                let rows = cards.len().div_ceil(cols.max(1));
                rows as f32 * (media::card_height_for(card_w, SHAPE) + 16.0) + 6.0
            }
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

pub fn hero_labels() -> [&'static str; 2] {
    [t("plugin.videos.action.watch"), t("plugin.videos.home.later")]
}

fn chip_width(text: &Text, c: &model::Chip) -> f32 {
    data::chip_width(text, &chip_label(c), false, false)
}

fn chip_label(c: &model::Chip) -> std::borrow::Cow<'_, str> {
    if c.menu {
        format!("{} ▾", c.label).into()
    } else {
        c.label.as_str().into()
    }
}

/// The row of chip block `b` on screen.
pub fn strip_view(p: &Videos, b: usize) -> R {
    p.lay.parts.get(b).and_then(|v| v.first()).map(|r| shift(p, *r)).unwrap_or_default()
}

/// A block's rect on screen.
pub fn block_rect(p: &Videos, i: usize) -> R {
    let body = p.lay.body;
    let (y, h) = p.lay.blocks.get(i).copied().unwrap_or((0.0, 0.0));
    (body.0, body.1 + y - p.scroll.offset(), body.2, h)
}

fn shift(p: &Videos, r: R) -> R {
    (r.0, r.1 + p.lay.body.1 - p.scroll.offset(), r.2, r.3)
}

/// The visible interactive items of the body, in screen coordinates.
pub fn body_items(p: &Videos) -> Vec<(R, Hit)> {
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
                if let Some(a) = parts.first() {
                    out.push((shift(p, *a), Hit::HeroAct(b16, 0)));
                }
                let n_dots = if items.len() > 1 { items.len() } else { 0 };
                let n_act = parts.len().saturating_sub(1 + n_dots);
                for (i, r) in parts.iter().enumerate().skip(1) {
                    let h = if i <= n_act { Hit::HeroAct(b16, (i - 1) as u8) } else { Hit::HeroDot(b16, (i - 1 - n_act) as u8) };
                    out.push((shift(p, *r), h));
                }
            }
            Block::Shelf { title, cards, first } => {
                let head = if title.is_empty() { 34.0 } else { SHELF_HEAD_H };
                let hr = (x0, br.1, cw, head);
                let sp = media::shelf_parts(hr, *first > 0, first + p.lay.shelf_cols < cards.len());
                if let Some(r) = sp.prev {
                    out.push((r, Hit::ShelfPrev(b16)));
                }
                if let Some(r) = sp.next {
                    out.push((r, Hit::ShelfNext(b16)));
                }
                let ch = media::card_height_for(p.lay.shelf_w, SHAPE);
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
            Block::Grid { cards } => {
                let (cols, w) = (p.lay.cols.max(1), p.lay.card_w);
                let ch = media::card_height_for(w, SHAPE) + 16.0;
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
            Block::Folders(f) => {
                for i in 0..f.len() {
                    let r = (x0 - 6.0, br.1 + i as f32 * FOLDER_H, cw + 12.0, FOLDER_H - 2.0);
                    if r.1 + r.3 >= top && r.1 <= bottom {
                        out.push((r, Hit::Folder(b16, i as u32)));
                    }
                }
            }
            Block::More => {
                let w = Button::new(t("plugin.videos.action.more"), ButtonKind::Secondary).width(&p.text);
                out.push(((x0 + (cw - w) / 2.0, br.1 + 10.0, w, 36.0), Hit::LoadMore));
            }
            _ => {}
        }
    }
    out
}

// ---------- painting ----------

pub fn paint(p: &mut Videos, cv: &mut Canvas) {
    if p.w < 1.0 {
        return;
    }
    let th = theme::current();
    let mut hits = std::mem::take(&mut p.hits);
    hits.clear();
    let mut want: Vec<Key> = Vec::new();
    if p.playing_page() {
        for (r, h) in p.player.hits() {
            hits.push((r, Hit::P(h)));
        }
        let fx = &p.fx;
        p.player.paint(cv, &mut p.text, &|h| fx.get(Hit::P(h)));
    } else {
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        paint_bar(p, cv, &mut hits);
        paint_rail(p, cv, &mut hits);
        paint_body(p, cv, &mut hits, &mut want);
    }
    paint_dialogs(p, cv, &mut hits);
    if let Some((m, _)) = &p.menu {
        hits.push((m.area(), Hit::Modal));
        m.paint(cv, &mut p.text);
    }
    if p.top_bar.menu_open() {
        let acts = top_actions(p);
        p.top_bar.paint_menu_with(cv, &mut p.text, &acts, |_| 0.0, |cv, _, a, x, y, c| {
            icon::draw(cv, a.icon(), x, y, 16.0, c);
            true
        });
    }
    if let Some(fc) = &mut p.chooser {
        hits.push(((0.0, 0.0, p.w, p.h), Hit::Modal));
        fc.paint(cv, &mut p.text);
    }
    p.tags.paint_menu(cv, &mut p.text);
    p.toast.paint(cv, &mut p.text);
    p.hits = hits;
    ask_pictures(p, want);
}

/// Asks for the pictures missing from the view (once per new set).
fn ask_pictures(p: &mut Videos, want: Vec<Key>) {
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

/// The picture of `url` at `w` px wide (16:9), or a note that it is wanted.
pub fn picture(covers: &mut Option<art::Covers>, want: &mut Vec<Key>, url: &str, a: R) -> Option<std::rc::Rc<lite_ui::tiny_skia::Pixmap>> {
    let src = art::source_of(url)?;
    let k = lite_ui::canvas::paint_scale();
    let (w, h) = ((a.2.round().max(1.0) * k).round() as u32, (a.3.round().max(1.0) * k).round() as u32);
    let key: Key = (src, w, h, (SHAPE.radius(a.3) * k).round() as u32);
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

fn paint_bar(p: &mut Videos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let th = theme::current();
    let b = p.lay.bar;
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
        if r.2 <= 0.0 {
            continue;
        }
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
        Section::Home => t("plugin.videos.search.home"),
        Section::Discover => t("plugin.videos.search.discover"),
        _ => t("plugin.videos.search.library"),
    };
    let placeholder = if s.2 < 90.0 { "" } else { placeholder };
    field::search_bar(cv, &mut p.text, s, &p.search, placeholder, p.fx.get(Hit::Search), p.fx.get(Hit::SearchClear));
    p.tags.paint_button(cv);
    let acts = top_actions(p);
    let fx = &p.fx;
    p.top_bar.paint_with(cv, &mut p.text, &acts, |a| fx.get(Hit::Act(a)), fx.get(Hit::More), |cv, _, a, x, y, c| {
        icon::draw(cv, a.icon(), x, y, 19.0, c);
        true
    });
}

fn paint_rail(p: &mut Videos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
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
    let s = &p.scan;
    let r = p.lay.status;
    if s.running && cv.visible(r.0, r.1, r.2, r.3) {
        let muted = th.color("palette.muted");
        if p.lay.compact {
            feedback::spinner(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 16.0, 0.0, muted);
        } else {
            feedback::spinner(cv, r.0 + 12.0, r.1 + r.3 / 2.0, 14.0, 0.0, muted);
            p.text.draw_fit(cv, t("plugin.videos.scan.running"), r.0 + 28.0, baseline(r, 12.0), 12.0, Weight::Regular, muted, r.2 - 30.0);
        }
    }
}

fn paint_body(p: &mut Videos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Key>) {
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
    // The pictures of the cards and the banner in view (asked for even when
    // this paint only redraws another area).
    let mut arts: Vec<(Hit, std::rc::Rc<lite_ui::tiny_skia::Pixmap>)> = Vec::new();
    for (r, h) in &items {
        let Hit::Card(b, i) = *h else { continue };
        let Some(cards) = model::block_cards(p, b as usize) else { continue };
        let url = cards[i as usize].art.clone();
        if url.is_empty() {
            continue;
        }
        if let Some(pm) = picture(&mut p.covers, want, &url, media::art_rect_for(*r, SHAPE)) {
            arts.push((*h, pm));
        }
    }
    let mut hero_art = None;
    for (bi, b) in p.blocks.iter().enumerate() {
        let br = block_rect(p, bi);
        if br.1 > body.1 + body.3 || br.1 + br.3 < body.1 {
            continue;
        }
        if let Block::Hero { items, .. } = b {
            let Some(a) = p.lay.parts[bi].first() else { continue };
            let url = items.get(p.hero.min(items.len().saturating_sub(1))).map(|i| i.0.clone()).unwrap_or_default();
            if !url.is_empty() {
                hero_art = picture(&mut p.covers, want, &url, *a);
            }
        }
    }
    let p2 = &mut *p;
    p2.tags.view = body;
    p2.tags.shift_to(body.1 + p2.lay.tags_y - p2.scroll.offset());
    clipped(cv, body, |cv| {
        paint_blocks(p2, cv, &items, &arts, hero_art.clone());
        p2.tags.paint_row(cv, &mut p2.text);
    });
    if p.scroll.scrolls() {
        p.scroll.paint_bar(cv, body);
    }
}

fn paint_blocks(p: &mut Videos, cv: &mut Canvas, items: &[(R, Hit)], arts: &[(Hit, std::rc::Rc<lite_ui::tiny_skia::Pixmap>)], hero_art: Option<std::rc::Rc<lite_ui::tiny_skia::Pixmap>>) {
    let th = theme::current();
    let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
    let body = p.lay.body;
    let x0 = body.0 + PAD;
    let cw = (body.2 - 2.0 * PAD).max(1.0);
    for (bi, b) in p.blocks.iter().enumerate() {
        let br = block_rect(p, bi);
        if !cv.visible(br.0, br.1, br.2, br.3) {
            continue;
        }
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
                        let c = &chips[i];
                        data::chip(cv, text, r, &chip_label(c), None, c.on, fx.get(Hit::Chip(b16, i as u16)), None);
                    }
                    strip.paint_fades(cv, v, th.color("palette.panel"));
                });
            }
            Block::Shelf { title, cards, first } => {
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
                if n == 0 || parts.is_empty() {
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
                let labels = hero_labels();
                let b16 = bi as u16;
                let fx = &p.fx;
                let item: HeroItem = item.clone();
                media::hero(cv, &mut p.text, r, &hp, hero_art.as_deref(), "ui/video", &item, &labels, shown, |i| fx.get(Hit::HeroAct(b16, i as u8)));
            }
            Block::Page { title, meta, .. } => {
                let big = if p.lay.compact { 18.0 } else { 24.0 };
                p.text.draw_fit(cv, title, x0, (br.1 + 4.0 + big).round(), big, Weight::Medium, fg, cw);
                p.text.draw_fit(cv, meta, x0, (br.1 + 22.0 + big).round(), 13.0, Weight::Regular, muted, cw);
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
    let playing_id = p.player.current().map(|i| i.id.clone()).unwrap_or_default();
    for (r, h) in items {
        if !cv.visible(r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 8.0) {
            continue;
        }
        let hover = p.fx.get(*h);
        match *h {
            Hit::Card(b, i) => {
                let Some(cards) = model::cards_of(&p.blocks, b as usize) else { continue };
                let c = &cards[i as usize];
                let art = arts.iter().find(|(hh, _)| hh == h).map(|(_, pm)| pm.clone());
                let current = c.item().is_some_and(|it| it.id == playing_id);
                media::card(cv, &mut p.text, *r, art.as_deref(), c.icon(), &c.title, &c.sub, SHAPE, current, hover);
                let a = media::art_rect_for(*r, SHAPE);
                if c.progress > 0.0 {
                    media::art_progress(cv, a, c.progress);
                }
                if !c.badge.is_empty() {
                    media::art_badge(cv, &mut p.text, a, &c.badge, None);
                }
                if c.item().is_some_and(|i| i.favorite) {
                    icon::draw(cv, "ui/star", a.0 + 14.0, a.1 + 14.0, 14.0, accent);
                }
            }
            Hit::PageAct(b, i) => {
                if let Some(Block::Page { acts, .. }) = p.blocks.get(b as usize) {
                    if let Some(a) = acts.get(i as usize) {
                        if r.2 <= 36.0 {
                            widgets::highlight(cv, *r, r.3 / 2.0, 0.10, hover);
                            icon::draw(cv, a.icon(), r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 18.0, if a.danger() { th.color("palette.danger") } else { fg });
                        } else {
                            let kind = if i == 0 { ButtonKind::Primary } else { ButtonKind::Secondary };
                            Button::new(a.label(), kind).paint(cv, &mut p.text, *r, hover);
                        }
                    }
                }
            }
            Hit::Folder(b, i) => {
                let Some(Block::Folders(f)) = p.blocks.get(b as usize) else { continue };
                let (_, name, n) = &f[i as usize];
                data::row_hover(cv, *r, hover);
                let cy = r.1 + r.3 / 2.0;
                icon::draw(cv, "ui/folder", r.0 + 22.0, cy, 18.0, accent);
                let end = p.text.draw_fit(cv, name, r.0 + 46.0, baseline(*r, 13.5), 13.5, Weight::Medium, fg, r.2 - 160.0);
                if *n >= 0 {
                    p.text.draw(cv, &model::plural("plugin.videos.meta.videos", *n), end + 10.0, baseline(*r, 12.0), 12.0, Weight::Regular, muted);
                }
                icon::draw(cv, "ui/chevron-right", r.0 + r.2 - 18.0, cy, 16.0, muted);
            }
            Hit::LoadMore => {
                Button::new(t("plugin.videos.action.more"), ButtonKind::Secondary).paint(cv, &mut p.text, *r, hover);
            }
            _ => {}
        }
    }
}

// ---------- dialogs ----------

pub fn place_settings(win: (f32, f32), s: &mut Settings) {
    let h = 22.0 + s.folders.len() as f32 * FOLDER_ROW + 8.0 + 36.0 + 26.0 + 22.0 + 40.0 + 44.0;
    s.modal = Modal::place(win, true, h);
}

/// Where the settings' parts are.
pub struct SettingsParts {
    pub rows: Vec<R>,
    pub add: R,
    pub reset: R,
    pub tool_label: R,
    pub tool: R,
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
    let aw = Button::new(t("plugin.videos.settings.add"), ButtonKind::Secondary).width(text);
    let add = (x, y, aw, 36.0);
    let reset = (x + aw + 8.0, y, 36.0, 36.0);
    y += 36.0 + 26.0;
    let tool_label = (x, y, w, 22.0);
    y += 22.0;
    let tool = (x + w - 36.0, y + 2.0, 36.0, 36.0);
    SettingsParts { rows, add, reset, tool_label, tool }
}

fn paint_dialogs(p: &mut Videos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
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
            let th = theme::current();
            let m = s.modal;
            m.paint(cv, &mut p.text, win, t("plugin.videos.settings.page"), hv(DHit::Close));
            hits.push((m.close, Hit::Dlg(DHit::Close)));
            let parts = settings_parts(&p.text, s);
            let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
            for (i, r) in parts.rows.iter().enumerate() {
                hits.push(((r.0 + r.2 - 36.0, r.1 + 4.0, 36.0, 36.0), Hit::Dlg(DHit::FolderRemove(i as u16))));
            }
            hits.push((parts.add, Hit::Dlg(DHit::AddFolder)));
            hits.push((parts.reset, Hit::Dlg(DHit::Reset)));
            if s.tool != ToolState::Working {
                hits.push((parts.tool, Hit::Dlg(DHit::Tool)));
            }
            let text = &mut p.text;
            clipped(cv, m.body, |cv| {
                let (x, w) = (m.body.0, m.body.2);
                field::label(cv, text, x, m.body.1, w, t("plugin.videos.settings.title"));
                for (i, (f, r)) in s.folders.iter().zip(parts.rows.iter()).enumerate() {
                    icon::draw(cv, "ui/folder", x + 10.0, r.1 + r.3 / 2.0, 16.0, muted);
                    let end = text.draw_fit(cv, &f.display, x + 28.0, baseline(*r, 13.5), 13.5, Weight::Medium, fg, w - 120.0);
                    if f.missing {
                        text.draw(cv, t("plugin.videos.settings.missing"), end + 10.0, baseline(*r, 12.0), 12.0, Weight::Regular, th.color("palette.danger"));
                    }
                    let rr = (r.0 + r.2 - 36.0, r.1 + 4.0, 36.0, 36.0);
                    widgets::highlight(cv, rr, 18.0, 0.10, hv(DHit::FolderRemove(i as u16)));
                    icon::draw(cv, "ui/close", rr.0 + 18.0, rr.1 + 18.0, 15.0, muted);
                }
                Button::new(t("plugin.videos.settings.add"), ButtonKind::Secondary).paint(cv, text, parts.add, hv(DHit::AddFolder));
                let rr = parts.reset;
                widgets::highlight(cv, rr, 18.0, 0.10, hv(DHit::Reset));
                icon::draw(cv, "ui/refresh", rr.0 + 18.0, rr.1 + 18.0, 16.0, muted);
                // yt-dlp: what plays YouTube.
                field::label(cv, text, x, parts.tool_label.1, w, "YouTube");
                let (line, icon_name) = match &s.tool {
                    ToolState::Missing => (t("plugin.videos.youtube.needTool").to_string(), "ui/download"),
                    ToolState::Found { version, own } => (i18n::tf("plugin.videos.youtube.toolVersion", &[("v", version)]), if *own { "ui/refresh" } else { "" }),
                    ToolState::Working => (t("plugin.videos.youtube.working").to_string(), ""),
                };
                let tr = parts.tool;
                text.draw_fit(cv, &line, x, baseline(tr, 13.0), 13.0, Weight::Regular, fg, w - 48.0);
                if s.tool == ToolState::Working {
                    feedback::spinner(cv, tr.0 + 18.0, tr.1 + 18.0, 16.0, 0.0, muted);
                } else if !icon_name.is_empty() {
                    widgets::highlight(cv, tr, 18.0, 0.10, hv(DHit::Tool));
                    icon::draw(cv, icon_name, tr.0 + 18.0, tr.1 + 18.0, 17.0, th.color("palette.accent"));
                }
            });
        }
        None => {}
    }
}
