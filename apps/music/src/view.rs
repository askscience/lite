//! Layout and painting of the window. Painting reads the layout made in
//! `layout` and draws only what is in view: the blocks of the scrolled range
//! (a long song list paints its visible rows only, found by index), and the
//! covers missing from that range are asked for once.
//!
//! The page begins at the top of the window, under the floating top (`lite_ui::top`):
//! its first block is its head (`lite_ui::head`), with a picture made once by
//! `Music::backs`, which gives the window its tint too.

use lite_ui::button::{Button, ButtonKind, IconButton, ICON, PILL_H};
use lite_ui::canvas::{clipped, fill_circle};
use lite_ui::chipstrip::ChipStrip;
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
use lite_ui::tiny_skia::Pixmap;
use lite_ui::top::{self, Fill, Mini};
use lite_ui::{chrome, i18n, icon, parts, theme, Canvas, Text, Weight};

use crate::covers::{self, Key};
use crate::model::{self, Block, CardKind};
use crate::{bar, t, Act, DHit, Dialog, Hit, Music, Section, Settings, LIB_VIEWS, SECTIONS};

/// The app's own tint, where the page shows no picture.
const OWN: Tint = Tint::new(285.0, 0.05);
const FOLDER_H: f32 = 46.0;
const VIEW_H: f32 = 38.3;
const GAP: f32 = media::GAP;
const FOLDER_ROW: f32 = 44.0;
/// Over the first section of a page, and over the others.
const FIRST: f32 = 6.0;
const NEXT: f32 = 28.0;
/// The buttons a row shows under the pointer, left of its time.
const TIME_W: f32 = 52.0;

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
pub fn menu_actions(p: &Music) -> Vec<Action<'static, Act>> {
    let named = |a: Act| Action::named(a, a.icon(), a.label());
    let mut v = Vec::new();
    if p.saved.section == Section::Library {
        v.push(named(Act::Rescan));
    }
    v.push(named(Act::Settings));
    if p.has_player() {
        v.push(named(Act::Queue).active(p.queue_open));
    }
    v
}

// ---------- the top ----------

pub type Pages = [(Hit, &'static str, &'static str); SECTIONS.len()];

pub fn pages() -> Pages {
    std::array::from_fn(|i| (Hit::Section(i as u8), t(SECTIONS[i].2), SECTIONS[i].1))
}

/// What the top of the window has now.
pub fn fill<'a>(p: &Music, pages: &'a Pages) -> Fill<'a, Hit> {
    let named = |a: Act| Action::named(Hit::Act(a), a.icon(), a.label());
    let mut actions = Vec::new();
    if p.now_open {
        actions.push(named(Act::Queue));
    } else if model::takes_tags(p) {
        actions.push(named(Act::Tags).active(p.tags.is_open()));
    }
    let back = if p.now_open {
        Some((Hit::P(crate::PHit::Close), t("plugin.music.action.back")))
    } else {
        (!p.trail.is_empty() || !p.query.is_empty()).then(|| (Hit::Back, t("plugin.music.action.back")))
    };
    let lists = !p.now_open && p.saved.section == Section::Library && p.saved.lib == crate::LibView::Playlists && p.trail.is_empty() && p.query.is_empty();
    Fill {
        pages,
        page: SECTIONS.iter().position(|s| s.0 == p.saved.section).unwrap_or(0),
        back,
        search: (!p.now_open).then(|| (Hit::Search, search_hint(p))),
        searching: !p.now_open && (p.search.focused || !p.search.is_empty()),
        actions,
        settings: Some((Hit::Act(Act::Settings), Act::Settings.label())),
        new: lists.then(|| (Hit::Act(Act::NewPlaylist), "ui/plus", Act::NewPlaylist.label())),
    }
}

fn search_hint(p: &Music) -> &'static str {
    match p.saved.section {
        Section::Radio => t("plugin.music.search.radio"),
        Section::Discover => t("plugin.music.search.discover"),
        _ => t("plugin.music.search.library"),
    }
}

/// Whether the page is scrolled so far that the top is a bar.
pub fn barred(p: &Music) -> bool {
    !p.now_open && top::scrolled(p.scroll.offset())
}

fn paint_top(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Key>) {
    let pages = pages();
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
    let mut picture = None;
    let mut title = String::new();
    if let (true, Some(Block::Page { art, title: name, .. })) = (bar && !p.trail.is_empty(), p.blocks.first()) {
        title.clone_from(name);
        if !art.is_empty() {
            picture = cover(&mut p.covers, want, &art.clone(), top::MINI_PX, Shape::Square);
        }
    }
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
pub fn head_art(p: &Music) -> &str {
    match p.blocks.first() {
        Some(Block::Hero { items, .. }) => items.get(p.hero.min(items.len().saturating_sub(1))).map_or("", |i| i.0.as_str()),
        Some(Block::Page { art, .. }) => art.as_str(),
        _ => "",
    }
}

/// The tint of what the window shows: the playing cover's on its page, the picture's in
/// the head, else the app's own.
pub fn tint(p: &Music) -> Tint {
    if p.now_open {
        return p.now_tint.as_ref().map_or(OWN, |n| n.1);
    }
    if head_art(p).is_empty() { OWN } else { p.backs.as_ref().and_then(|b| b.tint(0)).unwrap_or(OWN) }
}

fn head_actions(p: &Music, acts: &[Act]) -> Vec<HeadAction> {
    acts.iter()
        .enumerate()
        .map(|(i, a)| match a {
            Act::PlayAll if i == 0 => HeadAction::Key(a.icon(), a.label().into()),
            Act::Favorite => {
                let on = model::all_fav(p);
                HeadAction::Round(a.icon(), if on { Act::Unfavorite } else { Act::Favorite }.label().into(), on)
            }
            a => HeadAction::Round(a.icon(), a.label().into(), false),
        })
        .collect()
}

/// Lays the head out over a page `w` wide from `x`; `None` when the page has none.
fn layout_head(p: &mut Music, x: f32, w: f32) -> Option<Vec<R>> {
    let mut h = std::mem::take(&mut p.head);
    h.x = x;
    let mut parts = None;
    match p.blocks.first() {
        Some(Block::Hero { items, songs }) if !items.is_empty() => {
            let shown = p.hero.min(items.len() - 1);
            let (art, item) = &items[shown];
            let fav = songs.get(shown).is_some_and(|s| s.fav);
            let kind = if art.is_empty() { Kind::Plain } else { Kind::Full };
            let actions = vec![HeadAction::Key("ui/play", t("plugin.music.action.listen").into()), HeadAction::Round("ui/shuffle", t("plugin.music.home.mix").into(), false), HeadAction::Round("ui/heart", if fav { Act::Unfavorite } else { Act::Favorite }.label().into(), fav), HeadAction::Round("ui/more", Act::PageMore.label().into(), false)];
            h.layout(&p.text, w, &Content { kind, eyebrow: &item.kicker, title: &item.title, sub: &item.meta, actions, ..Content::default() });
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
            let min_height = if art.is_empty() { 190.0 } else { 0.0 };
            h.layout(&p.text, w, &Content { kind, eyebrow, title, sub: meta, actions: head_actions(p, acts), min_height, ..Content::default() });
            parts = Some(h.actions.clone());
        }
        _ => {}
    }
    p.head = h;
    parts
}

fn paint_head(p: &mut Music, cv: &mut Canvas, hits: usize) {
    let top = p.lay.body.1 - p.scroll.offset();
    let art = covers::source_of(head_art(p));
    let spec = p.head.spec(cv.scale());
    let made = match (&mut p.backs, art) {
        (Some(b), Some(src)) => {
            let id = src.clone();
            b.head(0, &id, &spec, move || Box::new(move || covers::large(&src).and_then(|l| covers::whole(&l)).or_else(|| covers::whole(&src))))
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

pub fn layout(p: &mut Music) {
    let (w, h) = (p.w, p.h);
    if w < 1.0 {
        return;
    }
    let compact = w <= chrome::NARROW;
    p.lay.compact = compact;
    let pages = pages();
    let fill = fill(p, &pages);
    // Another thing opens: the volume goes.
    let searching = fill.searching;
    p.top.layout(&p.text, w, &fill);
    p.vol_open &= !searching;
    p.lay.search = p.top.field.unwrap_or_default();
    // The player bar.
    let ph = if p.has_player() { bar::HEIGHT } else { 0.0 };
    p.lay.player = (0.0, h - ph, w, ph);
    // The library's views: a column beside its main pages, chips in a narrow window.
    let views = p.saved.section == Section::Library && p.trail.is_empty() && p.query.is_empty();
    let rail_w = if views && !compact { if w <= 960.0 { 210.0 } else { parts::SIDE_W } } else { 0.0 };
    p.lay.rail = (0.0, 0.0, rail_w, (h - ph).max(0.0));
    p.lay.status = Default::default();
    layout_rail(p);
    let mut body = (rail_w, 0.0, (w - rail_w).max(0.0), (h - ph).max(0.0));
    p.lay.queue = (0.0, 0.0, 0.0, 0.0);
    if p.queue_open && p.has_player() {
        if compact {
            p.lay.queue = body;
        } else {
            let qw = 320.0_f32.min(w * 0.45);
            p.lay.queue = (w - qw, 0.0, qw, body.3);
            body.2 = (body.2 - qw).max(0.0);
        }
    }
    p.lay.body = body;
    layout_blocks(p, model::takes_tags(p), views && compact);
    p.scroll.layout(p.lay.content_h, body.3);
    bar::layout_bar(p);
    bar::layout_queue(p);
}

/// The height of a song's row: one line where the page says the rest already.
pub fn row_h(one: bool) -> f32 {
    theme::line(if one { parts::ROW_ONE } else { parts::ROW_TWO })
}

/// The left edge and the width of a page's content.
fn column(p: &Music) -> (f32, f32) {
    let pad = parts::page_pad(p.lay.body.2);
    (p.lay.body.0 + pad, (p.lay.body.2 - 2.0 * pad).max(1.0))
}

fn layout_blocks(p: &mut Music, tags: bool, views: bool) {
    let body = p.lay.body;
    let (x0, cw) = column(p);
    let compact = p.lay.compact;
    let (cols, card_w) = media::grid(cw, if compact { media::CARD_MIN_NARROW } else { media::CARD_MIN }, GAP);
    p.lay.cols = cols;
    p.lay.card_w = card_w;
    p.lay.blocks.clear();
    p.lay.parts.clear();
    p.strips.resize_with(p.blocks.len(), ChipStrip::default);
    let mut y = top::H + 10.0;
    // The first block is the page's head.
    let mut first = 0;
    if let Some(parts) = layout_head(p, body.0, body.2) {
        y = p.head.h;
        first = 1;
        p.lay.blocks.push((0.0, y));
        p.lay.parts.push(parts);
        y += if p.w <= lite_ui::chrome::NARROW { 4.0 } else { FIRST };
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
    if tags {
        let active = model::active_tags(p);
        p.tags.know(&model::tag_groups(p.saved.section));
        p.tags.set_active(active);
    }
    let tags_h = if tags { p.tags.row_h() } else { 0.0 };
    if let Some(Block::Chips(c)) = p.blocks.get_mut(first) {
        *c = model::fold(std::mem::take(c), compact && tags_h > 0.0);
    }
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
    for (bi, b) in p.blocks.iter().enumerate().skip(first) {
        let over = if bi <= 1 { 14.0 } else { NEXT };
        let mut parts = Vec::new();
        let h = match b {
            Block::Chips(chips) => {
                // One row that never wraps: it scrolls sideways (LiteAura's `filterStrip`).
                let text = &p.text;
                p.strips[bi].layout(chips.iter().map(|c| chip_width(text, c)), cw);
                parts.push((x0, y, cw, data::CHIP_H));
                data::CHIP_H + 14.0
            }
            Block::Shelf { shape, .. } => {
                y += over;
                SHELF_HEAD_H + media::card_height_for(card_w, *shape)
            }
            Block::Title(_) => {
                y += over;
                SHELF_HEAD_H
            }
            Block::Grid { cards, shape } => cards.len().div_ceil(cols) as f32 * (media::card_height_for(card_w, *shape) + GAP),
            Block::Songs { list, one, .. } => list.len() as f32 * row_h(*one),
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

/// A chip's width: a menu chip has a chevron after its label.
fn chip_width(text: &Text, c: &model::Chip) -> f32 {
    data::chip_width(text, &chip_label(c), c.icon.is_some(), false)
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

/// The line of the library's views on screen (a narrow window).
pub fn views_view(p: &Music) -> R {
    let (x0, cw) = column(p);
    (x0, p.lay.body.1 + p.lay.views_y - p.scroll.offset(), cw, data::CHIP_H)
}

/// Whether the library's views are a line of chips now.
pub fn views_line(p: &Music) -> bool {
    p.lay.compact && p.saved.section == Section::Library && p.trail.is_empty() && p.query.is_empty()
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

/// The part of the page that takes presses: not what is under the bar.
fn open_body(p: &Music) -> R {
    let b = p.lay.body;
    if barred(p) { (b.0, b.1 + top::H, b.2, (b.3 - top::H).max(0.0)) } else { b }
}

/// The favourite and menu buttons of a song's row, left of its time.
fn row_buttons(r: R) -> (R, R) {
    let y = r.1 + (r.3 - ICON) / 2.0;
    let x = r.0 + r.2 - parts::ROW_PAD - TIME_W - ICON;
    ((x - ICON, y, ICON, ICON), (x, y, ICON, ICON))
}

/// Whether a row shows its buttons: under the pointer, and in a narrow window (a phone
/// has none) the song that plays.
fn row_open(p: &Music, b: u16, i: u32, current: bool) -> bool {
    current && p.lay.compact || matches!(p.fx.current(), Some(Hit::Row(x, y) | Hit::RowFav(x, y) | Hit::RowMenu(x, y)) if (x, y) == (b, i))
}

fn is_current(p: &Music, s: &model::Song) -> bool {
    !s.discover && p.ps.kind == "track" && s.id == p.ps.track_id
}

/// Whether a press on the play button of a card does something else than opening it.
fn plays(k: CardKind) -> bool {
    matches!(k, CardKind::Album | CardKind::Artist | CardKind::Genre | CardKind::Playlist | CardKind::DTrack | CardKind::DColl)
}

/// The visible interactive items of the body, in screen coordinates.
pub fn body_items(p: &Music) -> Vec<(R, Hit)> {
    let body = p.lay.body;
    let mut out = Vec::new();
    let (top, bottom) = (body.1, body.1 + body.3);
    let (x0, cw) = column(p);
    let w = p.lay.card_w;
    let card = |out: &mut Vec<(R, Hit)>, r: R, b: u16, i: usize, c: &model::Card, shape: Shape| {
        out.push((r, Hit::Card(b, i as u32)));
        let (me, play) = (Hit::Card(b, i as u32), Hit::CardPlay(b, i as u32));
        if shape != Shape::Round && plays(c.kind) && p.fx.current().is_some_and(|h| h == me || h == play) {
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
            Block::Hero { .. } => {
                let n = p.head.actions.len();
                out.extend(parts.iter().enumerate().map(|(i, r)| (shift(p, *r), if i < n { Hit::HeroAct(b16, i as u8) } else { Hit::HeroDot(b16, (i - n) as u8) })));
            }
            Block::Shelf { cards, first, shape, .. } => {
                let sp = media::shelf_parts((x0, br.1, cw, SHELF_HEAD_H), *first > 0, first + p.lay.cols < cards.len());
                if let Some(r) = sp.prev {
                    out.push((r, Hit::ShelfPrev(b16)));
                }
                if let Some(r) = sp.next {
                    out.push((r, Hit::ShelfNext(b16)));
                }
                let ch = media::card_height_for(w, *shape);
                for (k, i) in (*first..cards.len()).take(p.lay.cols).enumerate() {
                    let r = (media::grid_x(x0, cw, p.lay.cols, GAP, k), br.1 + SHELF_HEAD_H, w, ch);
                    card(&mut out, r, b16, i, &cards[i], *shape);
                }
            }
            Block::Page { .. } => {
                for (i, r) in parts.iter().enumerate() {
                    out.push((shift(p, *r), Hit::PageAct(b16, i as u8)));
                }
            }
            Block::Grid { cards, shape } => {
                let cols = p.lay.cols;
                let ch = media::card_height_for(w, *shape);
                let first_row = (((top - br.1) / (ch + GAP)).floor().max(0.0)) as usize;
                let last_row = (((bottom - br.1) / (ch + GAP)).ceil().max(0.0)) as usize;
                for i in (first_row * cols..(last_row + 1) * cols).take_while(|i| *i < cards.len()) {
                    let r = (media::grid_x(x0, cw, cols, GAP, i % cols), br.1 + (i / cols) as f32 * (ch + GAP), w, ch);
                    card(&mut out, r, b16, i, &cards[i], *shape);
                }
            }
            Block::Songs { list, one, .. } => {
                let rh = row_h(*one);
                let first = (((top - br.1) / rh).floor().max(0.0)) as usize;
                let last = ((((bottom - br.1) / rh).ceil().max(0.0)) as usize).min(list.len());
                for (i, song) in list.iter().enumerate().take(last).skip(first) {
                    let r = (x0 - parts::ROW_PAD, br.1 + i as f32 * rh, cw + 2.0 * parts::ROW_PAD, rh);
                    out.push((r, Hit::Row(b16, i as u32)));
                    if row_open(p, b16, i as u32, is_current(p, song)) {
                        let (fav, menu) = row_buttons(r);
                        out.push((menu, Hit::RowMenu(b16, i as u32)));
                        out.push((fav, Hit::RowFav(b16, i as u32)));
                    }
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
                let w = Button::new(t("plugin.music.action.more"), ButtonKind::Secondary).width(&p.text);
                out.push(((x0 + (cw - w) / 2.0, br.1 + 14.0, w, PILL_H), Hit::LoadMore));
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
        paint_body(p, cv, &mut hits, &mut want);
        paint_rail(p, cv, &mut hits);
        bar::paint_queue(p, cv, &mut hits);
        bar::paint_player(p, cv, &mut hits, &mut want);
    }
    paint_top(p, cv, &mut hits, &mut want);
    if p.vol_open && !p.now_open {
        bar::paint_volume(p, cv, &mut hits);
    }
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
    if let Some(fc) = &mut p.chooser {
        hits.push(((0.0, 0.0, p.w, p.h), Hit::Modal));
        fc.paint(cv, &mut p.text);
    }
    p.tags.paint_menu(cv, &mut p.text);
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
pub fn cover(covers: &mut Option<covers::Covers>, want: &mut Vec<Key>, url: &str, side: f32, shape: Shape) -> Option<std::rc::Rc<Pixmap>> {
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
pub fn layout_rail(p: &mut Music) {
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
fn paint_scan(p: &mut Music, cv: &mut Canvas, r: R) {
    let s = &p.scan;
    if !s.running || !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let muted = theme::current().color("palette.muted");
    let angle = s.done as f32 * 0.6;
    let label = if s.total > 0 { i18n::tf("plugin.music.scan.progress", &[("done", &s.done.to_string()), ("total", &s.total.to_string())]) } else { t("plugin.music.scan.running").to_string() };
    feedback::spinner(cv, r.0 + 20.0, r.1 + r.3 / 2.0, 14.0, angle, muted);
    p.text.draw_fit(cv, &label, r.0 + 36.0, baseline(r, 12.5), 12.5, Weight::Regular, muted, r.2 - 40.0);
}

fn paint_rail(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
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

fn paint_body(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Key>) {
    let body = p.lay.body;
    if body.2 < 1.0 || body.3 < 1.0 {
        return;
    }
    p.scroll.pane(cv, body);
    let items = body_items(p);
    let open = open_body(p);
    for (r, h) in &items {
        if let Some(c) = intersect(*r, open) {
            hits.push((c, *h));
        }
    }
    // The covers of the cards in view (asked for even when this paint only redraws
    // another area).
    let mut arts: Vec<(Hit, std::rc::Rc<Pixmap>)> = Vec::new();
    for (r, h) in &items {
        let Hit::Card(b, i) = *h else { continue };
        let Some(Block::Shelf { cards, shape, .. } | Block::Grid { cards, shape }) = p.blocks.get(b as usize) else { continue };
        let url = cards[i as usize].art.clone();
        let shape = *shape;
        if let Some(pm) = cover(&mut p.covers, want, &url, r.2, shape) {
            arts.push((*h, pm));
        }
    }
    let p2 = &mut *p;
    p2.tags.view = open;
    p2.tags.shift_to(body.1 + p2.lay.tags_y - p2.scroll.offset());
    clipped(cv, body, |cv| {
        paint_blocks(p2, cv, &items, &arts);
        p2.tags.paint_row(cv, &mut p2.text);
    });
    if p.scroll.scrolls() {
        p.scroll.paint_bar(cv, (body.0, body.1 + top::H, body.2, (body.3 - top::H).max(0.0)));
    }
}

fn paint_blocks(p: &mut Music, cv: &mut Canvas, items: &[(R, Hit)], arts: &[(Hit, std::rc::Rc<Pixmap>)]) {
    let th = theme::current();
    let (muted, accent) = (th.color("palette.muted"), th.accent_ink());
    let (x0, cw) = column(p);
    let headed = matches!(p.blocks.first(), Some(Block::Hero { .. } | Block::Page { .. }));
    if headed {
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
    // Static parts of the blocks.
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
                        paint_chip(cv, text, r, &chips[i], fx.get(Hit::Chip(b16, i as u16)));
                    }
                    strip.paint_fades(cv, v, th.color("palette.panel"));
                });
            }
            Block::Shelf { title, cards, first, .. } => {
                let hr = (x0, br.1, cw, SHELF_HEAD_H);
                let can = (*first > 0, first + p.lay.cols < cards.len());
                let sp = media::shelf_parts(hr, can.0, can.1);
                let b16 = bi as u16;
                media::shelf_head(cv, &mut p.text, hr, title, &sp, can, [p.fx.get(Hit::ShelfPrev(b16)), p.fx.get(Hit::ShelfNext(b16))]);
            }
            Block::Status { icon: ic_name, title, body: text, busy } => {
                if *busy {
                    feedback::loading_cards(cv, (x0, br.1, cw, br.3), p.lay.card_w);
                } else {
                    p.empty.paint_in(cv, &mut p.text, (x0, br.1, cw, br.3), ic_name, title, text);
                }
            }
            _ => {}
        }
    }
    // The interactive items.
    let playing_station = if p.ps.kind == "station" { p.ps.stationuuid.clone() } else { String::new() };
    let playing_album = if p.ps.kind == "track" { p.ps.album.clone() } else { String::new() };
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
                    CardKind::Album => !playing_album.is_empty() && c.key == playing_album,
                    _ => false,
                };
                let play = p.fx.get(Hit::CardPlay(b, i));
                let can_play = shape != Shape::Round && plays(c.kind);
                media::Card { art: art.as_deref(), icon: c.icon(), title: &c.title, sub: &c.sub, shape, current, play: can_play.then_some(play), lifts: true, hover: hover.max(play), ..media::Card::default() }.paint(cv, &mut p.text, *r);
                if c.kind == CardKind::Station && p.fav_stations.contains(&c.key) {
                    let a = media::art_rect_for(*r, shape);
                    icon::draw(cv, "ui/heart", a.0 + a.2 - 12.0, a.1 + 12.0, 16.0, accent);
                }
            }
            Hit::Row(b, i) => {
                let Some(Block::Songs { list, one, .. }) = p.blocks.get(b as usize) else { continue };
                let s = &list[i as usize];
                let row_hover = hover.max(p.fx.get(Hit::RowFav(b, i))).max(p.fx.get(Hit::RowMenu(b, i)));
                let current = is_current(p, s);
                data::row_ground(cv, *r, current, row_hover);
                let x = r.0 + parts::ROW_PAD;
                if current {
                    icon::draw(cv, if p.ps.playing() { "ui/music" } else { "ui/pause" }, x + 10.0, r.1 + r.3 / 2.0, 16.0, accent);
                } else {
                    p.text.draw_center(cv, &(i + 1).to_string(), x + 10.0, baseline(*r, 14.0), 14.0, Weight::Regular, muted);
                }
                let right = r.0 + r.2 - parts::ROW_PAD;
                let (fav, menu) = row_buttons(*r);
                let open = row_open(p, b, i, current);
                let end = if open || s.fav { fav.0 } else { right - TIME_W };
                let sub = if *one {
                    String::new()
                } else if s.album.is_empty() || p.lay.compact {
                    s.artist.clone()
                } else if s.artist.is_empty() {
                    s.album.clone()
                } else {
                    format!("{} · {}", s.artist, s.album)
                };
                let tx = x + 34.0;
                parts::row_text(cv, &mut p.text, *r, tx, (end - tx - 8.0).max(20.0), &s.title, &sub, current);
                if s.dur_ms > 0 {
                    parts::row_note(cv, &mut p.text, *r, right, &model::clock(s.dur_ms as f64 / 1000.0));
                }
                if open || s.fav {
                    IconButton::new("ui/heart").color(if s.fav { accent } else { muted }).paint(cv, fav, p.fx.get(Hit::RowFav(b, i)));
                }
                if open {
                    IconButton::new("ui/more").color(muted).paint(cv, menu, p.fx.get(Hit::RowMenu(b, i)));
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
                    parts::row_note(cv, &mut p.text, *r, right - 26.0, &model::plural("plugin.music.meta.tracks", *n));
                }
            }
            Hit::LoadMore => Button::new(t("plugin.music.action.more"), ButtonKind::Secondary).paint(cv, &mut p.text, *r, hover),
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

fn paint_chip(cv: &mut Canvas, text: &mut Text, r: R, c: &model::Chip, hover: f32) {
    data::chip(cv, text, r, &chip_label(c), c.icon, c.on, hover, None);
}

// ---------- dialogs ----------

/// The line height of the small print in the settings.
const HINT_LINE: f32 = 17.0;

pub fn place_settings(text: &Text, win: (f32, f32), s: &mut Settings) {
    let bw = Modal::body_width(win.0, true);
    let mut hint = Vec::new();
    text.wrap(t("plugin.music.settings.jamendoHint"), 12.0, Weight::Regular, bw, &mut hint);
    let h = 22.0 + s.folders.len() as f32 * FOLDER_ROW + 8.0 + 36.0 + 18.0 + s.online_row.layout(text, bw) + 18.0 + 22.0 + 40.0 + 8.0 + 36.0 + 10.0 + hint.len() as f32 * theme::line(HINT_LINE) + 8.0;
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
                    IconButton::new("ui/close").size(15.0).color(muted).paint(cv, rr, hv(DHit::FolderRemove(i as u16)));
                }
                Button::new(t("plugin.music.settings.add"), ButtonKind::Secondary).paint(cv, text, parts.add, hv(DHit::AddFolder));
                s.online_row.paint(cv, text, parts.online, if s.online { 1.0 } else { 0.0 }, hv(DHit::Online));
                field::label(cv, text, x, parts.field.1 - 22.0, w, "Jamendo");
                s.jamendo.paint(cv, text, parts.field, 14.0, t("plugin.music.settings.jamendoPlaceholder"));
                Button::new(t("plugin.music.settings.jamendoSave"), ButtonKind::Secondary).paint(cv, text, parts.save, hv(DHit::JamendoSave));
                let hint = t("plugin.music.settings.jamendoHint");
                let mut lines = Vec::new();
                text.wrap(hint, 12.0, Weight::Regular, w, &mut lines);
                for (i, (a, b)) in lines.into_iter().enumerate() {
                    let y = parts.save.1 + parts.save.3 + 10.0 + i as f32 * theme::line(HINT_LINE);
                    text.draw(cv, hint[a..b].trim_end(), x, baseline((x, y, w, theme::line(HINT_LINE)), 12.0), 12.0, Weight::Regular, muted);
                }
            });
        }
        None => {}
    }
}
