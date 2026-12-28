//! Layout and painting of the window. Painting reads the layout made in
//! `layout` and draws only what is in view: the blocks of the scrolled range
//! (a long grid paints its visible rows only, found by index), and the
//! pictures missing from that range are asked for once. While a video plays,
//! the page is the player's (`player.rs`): its header, the black stage under
//! the picture's subsurface and its control bar.
//!
//! The page begins at the top of the window, under the floating top (`lite_ui::top`): its
//! first block is its head (`lite_ui::head`), whose picture gives the window its tint.

use lite_ui::button::{Button, ButtonKind, IconButton, PILL_H};
use lite_ui::canvas::{clipped, fill_circle};
use lite_ui::compact::Action;
use lite_ui::data::{self, nav_row, NAV_ICON, NAV_ICON_X, NAV_LABEL_X};
use lite_ui::feedback::{self, Tone};
use lite_ui::field;
use lite_ui::geom::R;
use lite_ui::head::{self, Content, HeadAction, Kind};
use lite_ui::media::{self, Shape, SHELF_HEAD_H};
use lite_ui::overlay::Modal;
use lite_ui::text::baseline as line_at;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Mini};
use lite_ui::{chrome, i18n, icon, parts, theme, Canvas, Text, Weight};

use crate::art::{self, Key};
use crate::model::{self, Block};
use crate::{t, Act, DHit, Dialog, Hit, LibView, Section, Settings, ToolState, Videos, LIB_VIEWS, SECTIONS};

/// The app's own tint, where the page shows no picture.
pub const OWN: Tint = Tint::new(10.0, 0.05);
const FOLDER_H: f32 = 46.0;
const VIEW_H: f32 = 38.3;
const GAP: f32 = media::GAP;
const FOLDER_ROW: f32 = 44.0;
/// Under the head, and over the title of each shelf.
const FIRST: f32 = 6.0;
const OVER: f32 = 14.0;
/// The head of the home, and of a page with no picture.
const HERO_H: f32 = 400.0;
const PLAIN_H: f32 = 190.0;
/// The least width of a video's picture and of a standing one.
const WIDE_MIN: f32 = 240.0;
const TALL_MIN: f32 = 150.0;

pub fn baseline(r: R, size: f32) -> f32 {
    line_at(r.1, r.3, size)
}

/// The part of `r` inside `clip`, if any.
pub fn intersect(r: R, clip: R) -> Option<R> {
    let x0 = r.0.max(clip.0);
    let y0 = r.1.max(clip.1);
    let x1 = (r.0 + r.2).min(clip.0 + clip.2);
    let y1 = (r.1 + r.3).min(clip.1 + clip.3);
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}

/// What the window's menu in the top bar offers of the app's own.
pub fn menu_actions(p: &Videos) -> Vec<Action<'static, Act>> {
    let named = |a: Act| Action::named(a, a.icon(), a.label());
    let mut v = Vec::new();
    if p.saved.section == Section::Library {
        v.push(named(Act::Rescan));
    }
    if lists_shown(p) {
        v.push(named(Act::NewList));
    }
    if model::takes_tags(p) {
        v.push(named(Act::Tags));
    }
    v.push(named(Act::OpenFiles));
    v.push(named(Act::Settings));
    v
}

/// Whether the page is the lists'.
fn lists_shown(p: &Videos) -> bool {
    p.saved.section == Section::Library && p.saved.lib == LibView::Lists && p.trail.is_empty()
}

// ---------- the top ----------

pub type Pages = [(Hit, &'static str, &'static str); SECTIONS.len()];

pub fn pages(p: &Videos) -> Pages {
    let src = model::source(p);
    std::array::from_fn(|i| match SECTIONS[i].0 {
        // Called after what it shows.
        Section::Discover => (Hit::Section(i as u8), src.name(), model::source_icon(src.key())),
        _ => (Hit::Section(i as u8), t(SECTIONS[i].2), SECTIONS[i].1),
    })
}

/// What the top of the window has now.
pub fn fill<'a>(p: &Videos, pages: &'a Pages) -> Fill<'a, Hit> {
    let named = |a: Act| Action::named(Hit::Act(a), a.icon(), a.label());
    let mut actions = Vec::new();
    match p.saved.section {
        Section::Discover if model::takes_tags(p) => actions.push(named(Act::Tags).active(p.tags.is_open())),
        Section::Library if p.trail.is_empty() => actions.extend([named(Act::Rescan), named(Act::OpenFiles)]),
        _ => {}
    }
    Fill {
        pages,
        page: SECTIONS.iter().position(|s| s.0 == p.saved.section).unwrap_or(0),
        back: (!p.trail.is_empty() || !p.query.is_empty()).then(|| (Hit::Back, t("plugin.videos.action.back"))),
        search: Some((Hit::Search, search_hint(p))),
        searching: p.search.focused || !p.search.is_empty(),
        actions,
        settings: Some((Hit::Act(Act::Settings), Act::Settings.label())),
        new: (lists_shown(p) && p.query.is_empty()).then(|| (Hit::Act(Act::NewList), "ui/plus", Act::NewList.label())),
    }
}

fn search_hint(p: &Videos) -> &'static str {
    match p.saved.section {
        Section::Home => t("plugin.videos.search.home"),
        Section::Discover => t("plugin.videos.search.discover"),
        Section::Library => t("plugin.videos.search.library"),
    }
}

/// Whether the page is scrolled so far that the top is a bar.
pub fn barred(p: &Videos) -> bool {
    !p.playing_page() && top::scrolled(p.scroll.offset())
}

fn paint_top(p: &mut Videos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Key>) {
    let pages = pages(p);
    let fill = fill(p, &pages);
    // The hits go in on every paint, also one that redraws another area only: a paint
    // rebuilds the whole list.
    hits.extend(p.top.hits().map(|(r, k)| (r, k.unwrap_or(Hit::More))));
    let field = p.top.field;
    if let Some(r) = field {
        hits.push((r, Hit::Search));
        if let Some(c) = field::search_parts(r, !p.search.is_empty()).clear {
            hits.push((c, Hit::SearchClear));
        }
    }
    let bar = barred(p);
    // The page's picture and title, once its head is gone.
    let mut title = String::new();
    match p.blocks.first() {
        Some(Block::Page { title: name, .. }) if bar => title.clone_from(name),
        Some(Block::Hero { items, .. }) if bar => title.clone_from(&items[p.hero.min(items.len() - 1)].1.title),
        _ => {}
    }
    let url = if title.is_empty() { String::new() } else { head_art(p).to_string() };
    let picture = picture(&mut p.covers, want, &url, (0.0, 0.0, top::MINI_PX, top::MINI_PX), Shape::Square);
    let fx = &p.fx;
    let mini = (!title.is_empty()).then_some(Mini { picture: picture.as_deref(), title: &title });
    p.top.paint(cv, &mut p.text, &fill, mini, bar, |h| fx.get(h), fx.get(Hit::More));
    if let Some(r) = field {
        let hint = if r.2 < 90.0 { "" } else { search_hint(p) };
        field::search_bar(cv, &mut p.text, r, &p.search, hint, p.fx.get(Hit::Search), p.fx.get(Hit::SearchClear));
    }
}

// ---------- the head ----------

/// The picture of the page's head: its URL, empty when it has none.
pub fn head_art(p: &Videos) -> &str {
    match p.blocks.first() {
        Some(Block::Hero { items, .. }) => items.get(p.hero.min(items.len().saturating_sub(1))).map_or("", |i| i.0.as_str()),
        Some(Block::Page { art, .. }) => art.as_str(),
        _ => "",
    }
}

/// The tint of what the window shows: the picture's in the head, else the app's own.
pub fn tint(p: &Videos) -> Tint {
    if head_art(p).is_empty() || p.playing_page() { OWN } else { p.backs.as_ref().and_then(|b| b.tint(0)).unwrap_or(OWN) }
}

/// Lays the head out over a page `w` wide from `x`; `None` when the page has none.
fn layout_head(p: &mut Videos, x: f32, w: f32) -> Option<Vec<R>> {
    let mut h = std::mem::take(&mut p.head);
    h.x = x;
    let mut parts = None;
    let round = |a: Act| HeadAction::Round(a.icon(), a.label().into(), matches!(a, Act::Unfavorite | Act::Unwatched));
    match p.blocks.first() {
        Some(Block::Hero { items, .. }) if !items.is_empty() => {
            let (art, item) = &items[p.hero.min(items.len() - 1)];
            let kind = if art.is_empty() { Kind::Plain } else { Kind::Full };
            let actions = vec![HeadAction::Key("ui/play", t("plugin.videos.action.watch").into()), round(Act::Later), HeadAction::Round("ui/info", Act::SourcePage.label().into(), false)];
            h.layout(&p.text, w, &Content { kind, eyebrow: &item.kicker, title: &item.title, sub: &item.meta, actions, min_height: HERO_H, ..Content::default() });
            let mut v = h.actions.clone();
            // One dot for each item, at the right end of the actions.
            if items.len() > 1 {
                let cy = v[0].1 + v[0].3 / 2.0;
                let x1 = x + w - parts::page_pad(w) + 6.0;
                v.extend((0..items.len()).map(|i| (x1 - (items.len() - i) as f32 * 20.0, cy - 14.0, 20.0, 28.0)));
            }
            parts = Some(v);
        }
        Some(Block::Page { art, eyebrow, title, meta, acts }) => {
            let kind = if art.is_empty() { Kind::Plain } else { Kind::Right };
            // With no picture there is nothing to leave room for.
            let min_height = if art.is_empty() { PLAIN_H } else { 0.0 };
            let actions = acts.iter().enumerate().map(|(i, a)| if i == 0 && matches!(a, Act::Play | Act::PlayAll) { HeadAction::Key(a.icon(), a.label().into()) } else { round(*a) }).collect();
            h.layout(&p.text, w, &Content { kind, eyebrow, title, sub: meta, actions, min_height, ..Content::default() });
            parts = Some(h.actions.clone());
        }
        _ => {}
    }
    p.head = h;
    parts
}

fn paint_head(p: &mut Videos, cv: &mut Canvas, hits: usize) {
    let top = p.lay.body.1 - p.scroll.offset();
    let art = art::source_of(head_art(p));
    let spec = p.head.spec(cv.scale());
    let made = match (&mut p.backs, art) {
        (Some(b), Some(src)) => {
            let id = src.clone();
            b.head(0, &id, &spec, move || Box::new(move || art::whole(&src)))
        }
        _ => None,
    };
    let hero = matches!(p.blocks.first(), Some(Block::Hero { .. }));
    let fx = &p.fx;
    p.head.paint(cv, &mut p.text, top, made.as_deref(), |i| fx.get(if hero { Hit::HeroAct(0, i as u8) } else { Hit::PageAct(0, i as u8) }));
    if let Some(Block::Hero { items, .. }) = p.blocks.first() {
        let ink = theme::current().color("palette.text");
        let shown = p.hero.min(items.len().saturating_sub(1));
        for (i, r) in p.lay.parts[0].iter().skip(hits).enumerate() {
            let a = if i == shown { 1.0 } else { 0.4 + 0.4 * p.fx.get(Hit::HeroDot(0, i as u8)) };
            fill_circle(cv, r.0 + r.2 / 2.0, r.1 + top + r.3 / 2.0, if i == shown { 5.0 } else { 4.0 }, lite_ui::color::fade(ink, a));
        }
    }
}

// ---------- layout ----------

pub fn layout(p: &mut Videos, full: bool) {
    let (w, h) = (p.w, p.h);
    if w < 1.0 {
        return;
    }
    let compact = w <= chrome::NARROW;
    p.lay.compact = compact;
    if p.playing_page() {
        p.player.layout(&p.text, w, h, full);
        return;
    }
    p.player.lay = Default::default();
    let pages = pages(p);
    let fill = fill(p, &pages);
    p.top.layout(&p.text, w, &fill);
    p.lay.search = p.top.field.unwrap_or_default();
    // The library's views: a column beside its main pages, chips in a narrow window.
    let views = p.saved.section == Section::Library && p.trail.is_empty() && p.query.is_empty();
    let rail_w = if views && !compact { if w <= 960.0 { 210.0 } else { parts::SIDE_W } } else { 0.0 };
    p.lay.rail = (0.0, 0.0, rail_w, h);
    p.lay.status = Default::default();
    layout_rail(p);
    p.lay.body = (rail_w, 0.0, (w - rail_w).max(0.0), h);
    layout_blocks(p, model::takes_tags(p), views && compact);
    let mut room = 0.0;
    if p.player.mini {
        p.player.layout_mini(w, h);
        if p.player.corner.bottom() {
            // The last row can be scrolled free of the floating player.
            room = h - p.player.lay.bar.1;
        }
    }
    p.scroll.layout(p.lay.content_h + room, h);
}

/// The left edge and the width of a page's content.
fn column(p: &Videos) -> (f32, f32) {
    let pad = parts::page_pad(p.lay.body.2);
    (p.lay.body.0 + pad, (p.lay.body.2 - 2.0 * pad).max(1.0))
}

/// How many cards of `shape` stand beside each other, and how wide they are.
pub fn cols(p: &Videos, shape: Shape) -> (usize, f32) {
    let min = if p.lay.compact { media::CARD_MIN_NARROW } else if shape == Shape::Tall { TALL_MIN } else { WIDE_MIN };
    media::grid(column(p).1, min, GAP)
}

fn layout_blocks(p: &mut Videos, tags: bool, views: bool) {
    let body = p.lay.body;
    let (x0, cw) = column(p);
    let compact = p.lay.compact;
    p.lay.blocks.clear();
    p.lay.parts.clear();
    p.strips.resize_with(p.blocks.len(), Default::default);
    let mut y = top::H + 10.0;
    // The first block is the page's head.
    let mut first = 0;
    if let Some(parts) = layout_head(p, body.0, body.2) {
        y = p.head.h;
        first = 1;
        p.lay.blocks.push((0.0, y));
        p.lay.parts.push(parts);
        y += if compact { 4.0 } else { FIRST };
    }
    p.lay.views_y = y;
    if views {
        // The views of the library in one line, and the scan's progress under them.
        let text = &p.text;
        p.views.layout(LIB_VIEWS.iter().map(|v| data::chip_width(text, t(v.2), true, false)), cw);
        y += data::CHIP_H + 10.0;
        if p.scan.running {
            p.lay.status = (x0, y, cw, 30.0);
            y += 34.0;
        }
    }
    // The tags in use and the pinned ones: one line, beside the source when it
    // is there and leaves room, else over it.
    let active = if tags { model::active_tags(p) } else { Vec::new() };
    p.tags.set_active(active);
    let tags_h = if tags { p.tags.row_h() } else { 0.0 };
    let first_w = match p.blocks.get(first) {
        Some(Block::Chips(c)) => c.iter().map(|c| chip_width(&p.text, c) + 6.0).sum::<f32>() + 6.0,
        _ => 0.0,
    };
    let beside = first_w > 0.0 && cw - first_w >= 120.0;
    if tags && beside {
        p.tags.place(&p.text, (x0 + first_w, y, cw - first_w, tags_h));
    } else {
        p.tags.place(&p.text, (x0, y, if tags { cw } else { 0.0 }, tags_h));
        y += tags_h;
    }
    p.lay.tags_y = y - if beside { 0.0 } else { tags_h };
    for bi in first..p.blocks.len() {
        let mut parts = Vec::new();
        let h = match &p.blocks[bi] {
            Block::Chips(chips) => {
                let text = &p.text;
                p.strips[bi].layout(chips.iter().map(|c| chip_width(text, c)), cw);
                parts.push((x0, y, cw, data::CHIP_H));
                data::CHIP_H + 14.0
            }
            Block::Shelf { shape, .. } => {
                y += OVER;
                SHELF_HEAD_H + media::card_height_for(cols(p, *shape).1, *shape)
            }
            Block::Title(_) => {
                y += OVER;
                SHELF_HEAD_H
            }
            Block::Grid { cards } => {
                let (n, w) = cols(p, Shape::Wide);
                cards.len().div_ceil(n) as f32 * (media::card_height_for(w, Shape::Wide) + GAP)
            }
            Block::Folders(f) => f.len() as f32 * FOLDER_H,
            Block::Status { busy, .. } => {
                if *busy {
                    240.0
                } else {
                    260.0
                }
            }
            Block::More => PILL_H + 24.0,
            Block::Hero { .. } | Block::Page { .. } => 0.0,
        };
        p.lay.blocks.push((y, h));
        p.lay.parts.push(parts);
        y += h;
    }
    p.lay.content_h = y + if compact { 24.0 } else { 30.0 };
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

/// The line of the library's views on screen (a narrow window).
pub fn views_view(p: &Videos) -> R {
    let (x0, cw) = column(p);
    (x0, p.lay.body.1 + p.lay.views_y - p.scroll.offset(), cw, data::CHIP_H)
}

/// Whether the library's views are a line of chips now.
pub fn views_line(p: &Videos) -> bool {
    p.lay.compact && p.saved.section == Section::Library && p.trail.is_empty() && p.query.is_empty()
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

/// The part of the page that takes presses: not what is under the bar.
fn open_body(p: &Videos) -> R {
    let b = p.lay.body;
    if barred(p) { (b.0, b.1 + top::H, b.2, (b.3 - top::H).max(0.0)) } else { b }
}

/// The visible interactive items of the body, in screen coordinates.
pub fn body_items(p: &Videos) -> Vec<(R, Hit)> {
    let body = p.lay.body;
    let mut out = Vec::new();
    let (top, bottom) = (body.1, body.1 + body.3);
    let (x0, cw) = column(p);
    let card = |out: &mut Vec<(R, Hit)>, r: R, b: u16, i: usize, c: &model::Card| {
        let (me, play) = (Hit::Card(b, i as u32), Hit::CardPlay(b, i as u32));
        out.push((r, me));
        if c.plays() && p.fx.current().is_some_and(|h| h == me || h == play) {
            out.push((media::play_rect(r), play));
        }
    };
    if views_line(p) {
        let v = views_view(p);
        out.push((v, Hit::ViewStrip));
        out.extend(p.views.visible(v).filter_map(|(i, r)| Some((intersect(r, v)?, Hit::LibView(i as u8)))));
    }
    for (bi, b) in p.blocks.iter().enumerate() {
        let br = block_rect(p, bi);
        if br.1 > bottom || br.1 + br.3 < top {
            continue;
        }
        let b16 = bi as u16;
        let blocks_parts = &p.lay.parts[bi];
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
            Block::Hero { .. } => {
                let n = p.head.actions.len();
                out.extend(blocks_parts.iter().enumerate().map(|(i, r)| (shift(p, *r), if i < n { Hit::HeroAct(b16, i as u8) } else { Hit::HeroDot(b16, (i - n) as u8) })));
            }
            Block::Shelf { cards, first, shape, .. } => {
                let (cols, w) = cols(p, *shape);
                let sp = media::shelf_parts((x0, br.1, cw, SHELF_HEAD_H), *first > 0, first + cols < cards.len());
                if let Some(r) = sp.prev {
                    out.push((r, Hit::ShelfPrev(b16)));
                }
                if let Some(r) = sp.next {
                    out.push((r, Hit::ShelfNext(b16)));
                }
                let ch = media::card_height_for(w, *shape);
                for (k, i) in (*first..cards.len()).take(cols).enumerate() {
                    card(&mut out, (media::grid_x(x0, cw, cols, GAP, k), br.1 + SHELF_HEAD_H, w, ch), b16, i, &cards[i]);
                }
            }
            Block::Page { .. } => {
                for (i, r) in blocks_parts.iter().enumerate() {
                    out.push((shift(p, *r), Hit::PageAct(b16, i as u8)));
                }
            }
            Block::Grid { cards } => {
                let (cols, w) = cols(p, Shape::Wide);
                let ch = media::card_height_for(w, Shape::Wide);
                let first_row = (((top - br.1) / (ch + GAP)).floor().max(0.0)) as usize;
                let last_row = (((bottom - br.1) / (ch + GAP)).ceil().max(0.0)) as usize;
                for i in (first_row * cols..(last_row + 1) * cols).take_while(|i| *i < cards.len()) {
                    let r = (media::grid_x(x0, cw, cols, GAP, i % cols), br.1 + (i / cols) as f32 * (ch + GAP), w, ch);
                    card(&mut out, r, b16, i, &cards[i]);
                }
            }
            Block::Folders(f) => {
                for i in 0..f.len() {
                    let r = (x0 - parts::ROW_PAD, br.1 + i as f32 * FOLDER_H, cw + 2.0 * parts::ROW_PAD, FOLDER_H);
                    if r.1 + r.3 >= top && r.1 <= bottom {
                        out.push((r, Hit::Folder(b16, i as u32)));
                    }
                }
            }
            Block::More => {
                let w = Button::new(t("plugin.videos.action.more"), ButtonKind::Secondary).width(&p.text);
                out.push(((x0 + (cw - w) / 2.0, br.1 + 14.0, w, PILL_H), Hit::LoadMore));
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
        paint_body(p, cv, &mut hits, &mut want);
        paint_rail(p, cv, &mut hits);
        paint_top(p, cv, &mut hits, &mut want);
        if p.player.mini {
            hits.extend(p.player.hits().into_iter().map(|(r, h)| (r, Hit::P(h))));
            let fx = &p.fx;
            p.player.paint_mini(cv, &mut p.text, &|h| fx.get(Hit::P(h)));
        }
    }
    paint_dialogs(p, cv, &mut hits);
    if let Some((m, _)) = &p.menu {
        hits.push((m.area(), Hit::Modal));
        m.paint(cv, &mut p.text);
    }
    if p.top.bar.menu_open() {
        let pages = pages(p);
        let fill = fill(p, &pages);
        p.top.paint_menu(cv, &mut p.text, &fill, |_| 0.0);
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

/// The picture of `url` for the place `a`, or a note that it is wanted.
pub fn picture(covers: &mut Option<art::Covers>, want: &mut Vec<Key>, url: &str, a: R, shape: Shape) -> Option<std::rc::Rc<lite_ui::tiny_skia::Pixmap>> {
    let src = art::source_of(url)?;
    let k = lite_ui::canvas::paint_scale();
    let (w, h) = ((a.2.round().max(1.0) * k).round() as u32, (a.3.round().max(1.0) * k).round() as u32);
    let key: Key = (src, w, h, (shape.radius(a.2) * k).round() as u32);
    let c = covers.as_mut()?;
    match c.get(&key) {
        Some(pm) => Some(pm),
        None => {
            if c.missing(&key) {
                return None;
            }
            let near = c.near(&key);
            want.push(key);
            near
        }
    }
}

/// Where the rail's views stand now, and the scan's progress.
pub fn layout_rail(p: &mut Videos) {
    let rail_w = p.lay.rail.2;
    p.lay.views.clear();
    if rail_w > 0.0 {
        // The scan's progress stands under the views, or at the foot of a short window.
        let foot = if p.scan.running { 44.0 } else { 0.0 };
        let vh = theme::line(VIEW_H);
        let at = |i: usize| i as f32 * vh;
        let on = LIB_VIEWS.iter().position(|v| v.0 == p.saved.lib).map(|i| (at(i), at(i) + vh));
        let all = at(LIB_VIEWS.len()) + 6.0;
        let top = parts::SIDE_TOP;
        p.side.place((0.0, top, rail_w, (p.lay.rail.3 - top - foot).max(0.0)), all, on);
        p.lay.views.extend((0..LIB_VIEWS.len()).map(|i| p.side.row(at(i), vh, parts::SIDE_PAD)));
        p.lay.status = (parts::SIDE_PAD, top + all.min(p.side.area().3) + 2.0, rail_w - 2.0 * parts::SIDE_PAD, 36.0);
    }
}

/// The scan's progress: a spinner and how far it is.
fn paint_scan(p: &mut Videos, cv: &mut Canvas, r: R) {
    let s = &p.scan;
    if !s.running || !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let muted = theme::current().color("palette.muted");
    feedback::spinner(cv, r.0 + 20.0, r.1 + r.3 / 2.0, 14.0, 0.0, muted);
    p.text.draw_fit(cv, t("plugin.videos.scan.running"), r.0 + 36.0, baseline(r, 12.5), 12.5, Weight::Regular, muted, r.2 - 40.0);
}

fn paint_rail(p: &mut Videos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let r = p.lay.rail;
    if r.2 < 1.0 {
        return;
    }
    layout_rail(p);
    for i in 0..LIB_VIEWS.len() {
        hits.extend(p.side.seen(p.lay.views[i]).map(|r| (r, Hit::LibView(i as u8))));
    }
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    parts::side_ground(cv, r);
    let side = std::mem::take(&mut p.side);
    side.paint(cv, |cv| {
        for (i, (v, ic_name, key)) in LIB_VIEWS.iter().enumerate() {
            let r = p.lay.views[i];
            let label = p.text.fit(t(key), 14.0, Weight::Medium, r.2 - NAV_LABEL_X - 8.0);
            let fg = nav_row(cv, &mut p.text, r, &label, "", Tone::Neutral, *v == p.saved.lib, p.fx.get(Hit::LibView(i as u8)));
            icon::draw(cv, ic_name, r.0 + NAV_ICON_X, r.1 + r.3 / 2.0, NAV_ICON, fg);
        }
    });
    p.side = side;
    let r = p.lay.status;
    paint_scan(p, cv, r);
}

fn paint_body(p: &mut Videos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Key>) {
    let body = p.lay.body;
    if body.2 < 1.0 || body.3 < 1.0 {
        return;
    }
    let items = body_items(p);
    let open = open_body(p);
    for (r, h) in &items {
        if let Some(c) = intersect(*r, open) {
            hits.push((c, *h));
        }
    }
    // The pictures of the cards in view (asked for even when this paint only redraws
    // another area).
    let mut arts: Vec<(Hit, std::rc::Rc<lite_ui::tiny_skia::Pixmap>)> = Vec::new();
    for (r, h) in &items {
        let Hit::Card(b, i) = *h else { continue };
        let Some(cards) = model::cards_of(&p.blocks, b as usize) else { continue };
        let shape = p.blocks[b as usize].shape();
        if let Some(pm) = picture(&mut p.covers, want, &cards[i as usize].art, media::art_rect_for(*r, shape), shape) {
            arts.push((*h, pm));
        }
    }
    let p2 = &mut *p;
    p2.tags.view = open;
    p2.tags.shift_to(body.1 + p2.lay.tags_y - p2.scroll.offset());
    p2.scroll.pane(cv, body);
    clipped(cv, body, |cv| {
        paint_blocks(p2, cv, &items, &arts);
        p2.tags.paint_row(cv, &mut p2.text);
    });
    if p.scroll.scrolls() {
        p.scroll.paint_bar(cv, (body.0, body.1 + top::H, body.2, (body.3 - top::H).max(0.0)));
    }
}

fn paint_blocks(p: &mut Videos, cv: &mut Canvas, items: &[(R, Hit)], arts: &[(Hit, std::rc::Rc<lite_ui::tiny_skia::Pixmap>)]) {
    let th = theme::current();
    let (muted, accent) = (th.color("palette.muted"), th.accent_ink());
    let (x0, cw) = column(p);
    if matches!(p.blocks.first(), Some(Block::Hero { .. } | Block::Page { .. })) {
        let n = p.head.actions.len();
        paint_head(p, cv, n);
    } else {
        head::tone_down(cv, (p.lay.body.0, p.lay.body.1 - p.scroll.offset(), p.lay.body.2, 280.0));
    }
    if views_line(p) {
        let v = views_view(p);
        let (views, text, fx) = (&p.views, &mut p.text, &p.fx);
        let on = p.saved.lib;
        clipped(cv, v, |cv| {
            for (i, r) in views.visible(v) {
                let (view, _, key) = LIB_VIEWS[i];
                data::chip(cv, text, r, t(key), Some(VIEW_ICONS[i]), view == on, fx.get(Hit::LibView(i as u8)), None);
            }
            views.paint_fades(cv, v, th.color("palette.panel"));
        });
        let r = shift(p, p.lay.status);
        paint_scan(p, cv, r);
    }
    for (bi, b) in p.blocks.iter().enumerate() {
        let br = block_rect(p, bi);
        if !cv.visible(br.0, br.1, br.2, br.3) {
            continue;
        }
        match b {
            Block::Title(s) => media::heading(cv, &mut p.text, x0, line_at(br.1, 27.5, media::HEADING), s, cw),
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
            Block::Shelf { title, cards, first, shape } => {
                let hr = (x0, br.1, cw, SHELF_HEAD_H);
                let can = (*first > 0, first + cols(p, *shape).0 < cards.len());
                let sp = media::shelf_parts(hr, can.0, can.1);
                let b16 = bi as u16;
                media::shelf_head(cv, &mut p.text, hr, title, &sp, can, [p.fx.get(Hit::ShelfPrev(b16)), p.fx.get(Hit::ShelfNext(b16))]);
            }
            Block::Status { icon: ic_name, title, body: text, busy } => {
                if *busy {
                    feedback::loading_cards(cv, (x0, br.1, cw, br.3), cols(p, Shape::Wide).1);
                } else {
                    p.empty.paint_in(cv, &mut p.text, (x0, br.1, cw, br.3), ic_name, title, text);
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
                let shape = p.blocks[b as usize].shape();
                let c = &cards[i as usize];
                let art = arts.iter().find(|(hh, _)| hh == h).map(|(_, pm)| pm.clone());
                let current = c.item().is_some_and(|it| it.id == playing_id);
                let play = p.fx.get(Hit::CardPlay(b, i));
                media::Card { art: art.as_deref(), icon: c.icon(), title: &c.title, sub: &c.sub, shape, current, progress: c.progress, play: c.plays().then_some(play), lifts: true, hover: hover.max(play), ..Default::default() }.paint(cv, &mut p.text, *r);
                let a = media::art_rect_for(*r, shape);
                if !c.badge.is_empty() {
                    media::art_badge(cv, &mut p.text, a, &c.badge, None);
                }
                if c.item().is_some_and(|i| i.favorite) {
                    icon::draw(cv, "ui/star", a.0 + a.2 - 16.0, a.1 + a.3 - 18.0, 14.0, accent);
                }
            }
            Hit::Folder(b, i) => {
                let Some(Block::Folders(f)) = p.blocks.get(b as usize) else { continue };
                let (_, name, n) = &f[i as usize];
                data::row_ground(cv, *r, false, hover);
                let x = r.0 + parts::ROW_PAD;
                icon::draw(cv, "ui/folder", x + 10.0, r.1 + r.3 / 2.0, 20.0, accent);
                parts::row_text(cv, &mut p.text, *r, x + 34.0, r.2 - 200.0, name, "", false);
                let right = r.0 + r.2 - parts::ROW_PAD;
                icon::draw(cv, "ui/chevron-right", right - 8.0, r.1 + r.3 / 2.0, 16.0, muted);
                if *n >= 0 {
                    parts::row_note(cv, &mut p.text, *r, right - 26.0, &model::plural("plugin.videos.meta.videos", *n));
                }
            }
            Hit::LoadMore => Button::new(t("plugin.videos.action.more"), ButtonKind::Secondary).paint(cv, &mut p.text, *r, hover),
            _ => {}
        }
    }
}

/// The icons of [`LIB_VIEWS`] as a chip takes them.
const VIEW_ICONS: [lite_ui::icons::IconFn; LIB_VIEWS.len()] = [
    |cv, x, y, s, c| _ = icon::draw(cv, LIB_VIEWS[0].1, x, y, s, c),
    |cv, x, y, s, c| _ = icon::draw(cv, LIB_VIEWS[1].1, x, y, s, c),
    |cv, x, y, s, c| _ = icon::draw(cv, LIB_VIEWS[2].1, x, y, s, c),
    |cv, x, y, s, c| _ = icon::draw(cv, LIB_VIEWS[3].1, x, y, s, c),
    |cv, x, y, s, c| _ = icon::draw(cv, LIB_VIEWS[4].1, x, y, s, c),
    |cv, x, y, s, c| _ = icon::draw(cv, LIB_VIEWS[5].1, x, y, s, c),
    |cv, x, y, s, c| _ = icon::draw(cv, LIB_VIEWS[6].1, x, y, s, c),
    |cv, x, y, s, c| _ = icon::draw(cv, LIB_VIEWS[7].1, x, y, s, c),
];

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
                    IconButton::new("ui/close").size(15.0).color(muted).paint(cv, rr, hv(DHit::FolderRemove(i as u16)));
                }
                Button::new(t("plugin.videos.settings.add"), ButtonKind::Secondary).paint(cv, text, parts.add, hv(DHit::AddFolder));
                let rr = parts.reset;
                IconButton::new("ui/refresh").size(16.0).color(muted).paint(cv, rr, hv(DHit::Reset));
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
                    IconButton::new(icon_name).size(17.0).color(th.color("palette.accent")).paint(cv, tr, hv(DHit::Tool));
                }
            });
        }
        None => {}
    }
}
