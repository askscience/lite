//! What the window does with the pointer and the keys: the bars, the rail,
//! the cards, rows and chips of a page, the player's controls (a press on
//! the progress bar or the volume seeks or sets while dragging), the menus,
//! the dialogs, and the `debug …` messages of the screenshot tests.

use std::time::Instant;

use lite_music_core::discover;
use lite_music_core::library;
use lite_music_core::store;
use lite_ui::app::{Cx, Id, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::dialog::{Confirm, DialogEvent, Prompt};
use lite_ui::field::{FieldEvent, TextField, ToggleRow};
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Options};
use lite_ui::geom::{inflate, inside};
use lite_ui::pinned::{Tag, TagEvent, Took};
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::overlay::Modal;
use lite_ui::{keys::code, Key, R};

use crate::model::{self, Block, CardKind, ChipAct};
use crate::net::{Job, Then};
use crate::{bar, indexer, proto, t, view, Act, ConfirmFor, DHit, Detail, Dialog, Drag, FolderRow, Hit, LibView, MenuFor, Music, PHit, PromptFor, RadioList, Section, Settings, LIB_VIEWS, SEARCH_DELAY, SECTIONS, USER};

const ALL: [Act; 26] = [
    Act::Rescan,
    Act::FullRescan,
    Act::Settings,
    Act::Queue,
    Act::PlayAll,
    Act::ShuffleAll,
    Act::NewPlaylist,
    Act::RenamePlaylist,
    Act::DeletePlaylist,
    Act::Play,
    Act::PlayNext,
    Act::AddToQueue,
    Act::AddToPlaylist,
    Act::GoAlbum,
    Act::GoArtist,
    Act::Favorite,
    Act::Unfavorite,
    Act::RemoveFromPlaylist,
    Act::Download,
    Act::SourcePage,
    Act::QueueRemove,
    Act::QueueUp,
    Act::QueueDown,
    Act::QueueClear,
    Act::Tags,
    Act::PageMore,
];

fn act_of(id: u32) -> Option<Act> {
    ALL.iter().copied().find(|a| *a as u32 == id)
}

fn item(a: Act) -> Entry {
    let mut it = Item::new(a as u32, a.label(), a.icon());
    it.danger = a.danger();
    Entry::Item(it)
}

/// Menu ids of the playlists in "Add to playlist" (the first is "New playlist").
const PLAYLIST_ID: u32 = 1000;
/// Menu ids of the countries (the first is "Worldwide").
const COUNTRY_ID: u32 = 2000;
const SOURCE_ID: u32 = 3000;
/// The library's views in one line, among the rows of chips.
const VIEWS: u16 = u16::MAX;

/// Opens a link in the desktop's browser.
fn open_link(url: &str) {
    if url.starts_with("https://") || url.starts_with("http://") {
        lite_core::open::later(url);
    }
}

impl Music {
    /// The topmost hit under (x, y): dialogs and menus first, then the rest.
    pub fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    pub fn on_pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if let Some(fc) = &mut self.chooser {
            let e = fc.pointer(&self.text, ev, cx.modifiers());
            return self.chooser_event(cx, e);
        }
        if let Pointer::Enter { x, y } | Pointer::Motion { x, y } = ev {
            self.pointer = (x, y);
            if let Some(d) = self.drag {
                self.drag_to(cx, d, x);
                return;
            }
        }
        let free = self.menu.is_none() && self.dialog.is_none() && !self.top.bar.menu_open() && !self.now_open;
        let over = self.queue_open && inside(self.lay.queue, self.pointer.0, self.pointer.1);
        if self.tags.is_open() || free && !over {
            let took = self.tags.pointer(&self.text, ev, Some(self.pointer), (self.w, self.h));
            if self.tags_did(cx, took) {
                return;
            }
        }
        if let (Pointer::Motion { x, .. }, Some((b, _))) = (ev, self.strip_press) {
            if self.strip(b).is_some_and(|s| s.drag(x)) {
                cx.mark_area(self.id, self.strip_area(b));
            }
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => self.motion(cx, x, y),
            Pointer::Leave => {
                for h in self.fx.hover(None) {
                    self.mark_hit(cx, h);
                }
            }
            Pointer::Release { button: BTN_LEFT, x, y } => {
                // A chip acts on release, unless its row was dragged.
                if let Some((b, chip)) = self.strip_press.take() {
                    let dragged = self.strip(b).is_some_and(|s| s.release());
                    match (dragged, chip) {
                        (false, Some(i)) if b == VIEWS => self.set_lib_view(cx, LIB_VIEWS[i as usize % LIB_VIEWS.len()].0),
                        (false, Some(i)) => self.chip(cx, b as usize, i as usize, x, y),
                        _ => {}
                    }
                }
                if let Some(Drag::Seek(_)) = self.drag {
                    self.drag_to(cx, Drag::Seek(0.0), x);
                    if let Some(Drag::Seek(f)) = self.drag {
                        if self.ps.duration > 0.0 {
                            proto::send(&format!("seek {:.2}", f as f64 * self.ps.duration));
                            self.ps.position = f as f64 * self.ps.duration;
                            self.ps.at = proto::now_ms();
                        }
                    }
                }
                self.drag = None;
            }
            Pointer::Press { button: button @ (BTN_LEFT | BTN_RIGHT), x, y } => {
                if self.top.bar.menu_open() {
                    let pages = view::pages();
                    let fill = view::fill(self, &pages);
                    let chosen = self.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).and_then(|(_, i)| self.top.menu_action(&fill, i));
                    if let Some(r) = self.top.bar.close_menu() {
                        cx.mark_area(self.id, inflate(r, 16.0));
                    }
                    if let Some(h) = chosen {
                        self.press(cx, h, x, y, BTN_LEFT);
                    }
                    return;
                }
                if let Some((m, _)) = &mut self.menu {
                    match m.click(&self.text, x, y) {
                        Click::Item(item) => {
                            let what = self.menu.take().map(|(m, w)| {
                                cx.mark_area(self.id, inflate(m.area(), 16.0));
                                w
                            });
                            if let Some(w) = what {
                                self.menu_command(cx, item, w);
                            }
                        }
                        Click::Inside => {}
                        Click::Outside => {
                            if let Some((m, _)) = self.menu.take() {
                                cx.mark_area(self.id, inflate(m.area(), 16.0));
                            }
                        }
                    }
                    return;
                }
                if let Some(Dialog::Prompt(p, _)) = &mut self.dialog {
                    if inside(p.field_r, x, y) {
                        p.press(&self.text, x, y);
                        cx.mark(self.id);
                        return;
                    }
                }
                let hit = self.hit_at(x, y);
                if self.vol_open && !matches!(hit, Some(Hit::P(PHit::Loud | PHit::Mute | PHit::Volume | PHit::Ground))) {
                    self.vol_open = false;
                    cx.mark(self.id);
                }
                match hit {
                    // The page under the floating top moves the window, as the top does.
                    Some(Hit::Modal) | None if y < lite_ui::top::H && self.dialog.is_none() => {
                        self.blur_search(cx);
                        cx.begin_move(id);
                    }
                    Some(h) => self.press(cx, h, x, y, button),
                    None => self.blur_search(cx),
                }
            }
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if self.menu.is_some() || self.dialog.is_some() || self.now_open {
                    return;
                }
                // Over a chip row that is wider than the window: sideways.
                let strip = self.hits.iter().rev().find_map(|(r, h)| match h {
                    Hit::Strip(b) if inside(*r, x, y) => Some(*b),
                    Hit::ViewStrip if inside(*r, x, y) => Some(VIEWS),
                    _ => None,
                });
                if let Some(b) = strip.filter(|b| self.strip(*b).is_some_and(|s| s.wheel(dy))) {
                    cx.mark_area(self.id, self.strip_area(b));
                } else if inside(self.lay.queue, x, y) {
                    if self.qscroll.by(dy) {
                        cx.mark_area(self.id, self.lay.queue);
                    }
                } else if self.lay.rail.2 > 0.0 && self.side.wheel(x, y, dy) {
                    cx.mark_area(self.id, self.lay.rail);
                } else if inside(self.lay.body, x, y) && self.scroll.by(dy) {
                    self.mark_scrolled(cx);
                }
            }
            _ => {}
        }
    }

    fn motion(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        if let Some((m, _)) = &mut self.menu {
            if m.pointer(&self.text, x, y) {
                let r = m.area();
                cx.mark_area(self.id, inflate(r, 16.0));
            }
            return;
        }
        let h = self.hit_at(x, y).filter(|h| !matches!(h, Hit::Modal | Hit::ViewStrip | Hit::P(PHit::Seek | PHit::Ground)));
        let h = if self.dialog.is_some() { h.filter(|h| matches!(h, Hit::Dlg(_))) } else { h };
        for c in self.fx.hover(h) {
            self.mark_hit(cx, c);
            // A row's buttons light the row too, a card's play button the card.
            match c {
                Hit::RowFav(b, i) | Hit::RowMenu(b, i) => self.mark_hit(cx, Hit::Row(b, i)),
                Hit::CardPlay(b, i) => self.mark_hit(cx, Hit::Card(b, i)),
                _ => {}
            }
        }
    }

    fn drag_to(&mut self, cx: &mut Cx<Self>, d: Drag, x: f32) {
        match d {
            Drag::Seek(_) => {
                let f = if self.now_open {
                    let s = bar::now_parts(self).seek;
                    ((x - s.0) / s.2.max(1.0)).clamp(0.0, 1.0)
                } else {
                    self.bar.frac(x)
                };
                self.drag = Some(Drag::Seek(f));
                for r in bar::progress_areas(self) {
                    cx.mark_area(self.id, r);
                }
            }
            Drag::Volume => {
                if let Some(v) = bar::volume_rect(self) {
                    let f = ((x - v.0 - 8.0) / (v.2 - 16.0).max(1.0)).clamp(0.0, 1.0);
                    let n = (f * 100.0).round() as u32;
                    if n != self.ps.volume || self.ps.muted {
                        self.ps.volume = n;
                        self.ps.muted = false;
                        proto::send(&format!("volume {n}"));
                        // The mute button at its left with it.
                        cx.mark_area(self.id, (v.0 - 44.0, v.1 - 6.0, v.2 + 48.0, v.3 + 12.0));
                    }
                }
            }
        }
    }

    /// A row of chips by its block, or the library's views ([`VIEWS`]).
    fn strip(&mut self, b: u16) -> Option<&mut lite_ui::chipstrip::ChipStrip> {
        if b == VIEWS { Some(&mut self.views) } else { self.strips.get_mut(b as usize) }
    }

    fn strip_area(&self, b: u16) -> R {
        if b == VIEWS { view::views_view(self) } else { view::strip_view(self, b as usize) }
    }

    pub fn blur_search(&mut self, cx: &mut Cx<Self>) {
        if self.search.focused {
            self.search.focused = false;
            self.relayout(cx);
        }
    }

    fn press(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32, y: f32, button: u32) {
        lite_ui::app::trace_input(format_args!("acted press {h:?}"));
        if !matches!(h, Hit::Search | Hit::SearchClear) {
            self.blur_search(cx);
        }
        if button == BTN_RIGHT {
            match h {
                Hit::Row(b, i) | Hit::RowMenu(b, i) => self.song_menu(cx, b, i, (x, y, 1.0, 1.0)),
                Hit::Card(b, i) | Hit::CardPlay(b, i) => self.card_menu(cx, b, i, (x, y, 1.0, 1.0)),
                Hit::QRow(i) => self.queue_menu(cx, i, (x, y, 1.0, 1.0)),
                _ => {}
            }
            return;
        }
        match h {
            Hit::Section(i) => {
                if let Some((s, _, _)) = SECTIONS.get(i as usize) {
                    self.set_section(cx, *s);
                }
            }
            // In a line of chips it acts on release.
            Hit::LibView(i) if view::views_line(self) => {
                self.strip_press = Some((VIEWS, Some(i as u16)));
                self.views.press(x);
            }
            Hit::ViewStrip => {
                self.strip_press = Some((VIEWS, None));
                self.views.press(x);
            }
            Hit::LibView(i) => {
                if let Some((v, _, _)) = LIB_VIEWS.get(i as usize) {
                    self.set_lib_view(cx, *v);
                }
            }
            Hit::Back => {
                self.back(cx);
            }
            Hit::Search => {
                if !self.search.focused {
                    self.search.focused = true;
                    self.relayout(cx);
                }
                self.search.click(&self.text, self.lay.search, x, 13.5);
                cx.mark_area(self.id, self.lay.search);
            }
            Hit::SearchClear => {
                self.search.set("");
                self.run_search(cx);
            }
            Hit::Act(a) => self.act(cx, a),
            Hit::More => {
                let pages = view::pages();
                let fill = view::fill(self, &pages);
                if let Some(r) = self.top.toggle_menu(&self.text, &fill, (self.w, self.h)) {
                    cx.mark_area(self.id, inflate(r, 16.0));
                }
            }
            Hit::Chip(b, i) => {
                self.strip_press = Some((b, Some(i)));
                if let Some(s) = self.strips.get_mut(b as usize) {
                    s.press(x);
                }
            }
            Hit::Strip(b) => {
                self.strip_press = Some((b, None));
                if let Some(s) = self.strips.get_mut(b as usize) {
                    s.press(x);
                }
            }
            Hit::Card(b, i) => self.card(cx, b as usize, i as usize),
            Hit::CardPlay(b, i) => self.menu_command(cx, Act::Play as u32, MenuFor::Card(b, i)),
            Hit::ShelfPrev(b) | Hit::ShelfNext(b) => {
                let cols = self.lay.cols;
                if let Some(Block::Shelf { first, cards, .. }) = self.blocks.get_mut(b as usize) {
                    *first = if matches!(h, Hit::ShelfPrev(_)) { first.saturating_sub(cols) } else { (*first + cols).min(cards.len().saturating_sub(1)) };
                    cx.mark_area(self.id, view::block_rect(self, b as usize));
                }
            }
            Hit::HeroAct(b, i) => {
                let Some((songs, disc)) = model::block_songs(self, b as usize) else { return };
                let ids: Vec<String> = songs.iter().map(|s| s.id.clone()).collect();
                let start = self.hero.min(ids.len().saturating_sub(1));
                let shuffle = i == 1;
                match i {
                    2 => {
                        self.press(cx, Hit::RowFav(b, start as u32), x, y, button);
                        return self.relayout(cx);
                    }
                    3 => {
                        let r = self.hits.iter().find(|(_, k)| *k == h).map_or((x, y, 1.0, 1.0), |(r, _)| *r);
                        return self.song_menu(cx, b, start as u32, r);
                    }
                    _ => {}
                }
                if disc {
                    self.resolve(ids, Then::Load { start, shuffle });
                } else {
                    self.play_ids(&ids, start, shuffle);
                }
            }
            Hit::HeroDot(b, i) => {
                let _ = b;
                self.hero = i as usize;
                self.relayout(cx);
            }
            Hit::Row(b, i) => {
                if let Some((list, disc)) = model::block_songs(self, b as usize) {
                    let ids: Vec<String> = list.iter().map(|s| s.id.clone()).collect();
                    if disc {
                        self.resolve(ids, Then::Load { start: i as usize, shuffle: false });
                    } else {
                        self.play_ids(&ids, i as usize, false);
                    }
                }
            }
            Hit::RowFav(b, i) => {
                if let Some((list, disc)) = model::block_songs(self, b as usize) {
                    let s = list[i as usize].clone();
                    if disc {
                        self.resolve(vec![s.id], Then::Favorite(true));
                    } else {
                        self.set_favorite(cx, &[s.id], !s.fav);
                    }
                }
            }
            Hit::RowMenu(b, i) => {
                let r = self.hits.iter().find(|(_, hh)| *hh == h).map(|(r, _)| *r).unwrap_or((x, y, 1.0, 1.0));
                self.song_menu(cx, b, i, r);
            }
            Hit::Folder(b, i) => {
                if let Some(Block::Folders(f)) = self.blocks.get(b as usize) {
                    let path = f[i as usize].0.clone();
                    self.open_detail(cx, Detail::Folder(path));
                }
            }
            Hit::PageAct(b, i) => {
                if let Some(Block::Page { acts, .. }) = self.blocks.get(b as usize) {
                    if let Some(a) = acts.get(i as usize).copied() {
                        if a == Act::PageMore {
                            self.page_menu(cx, i);
                        } else {
                            self.act(cx, a);
                        }
                    }
                }
            }
            Hit::LoadMore => {
                model::load_more(self);
                self.relayout(cx);
            }
            Hit::P(ph) => self.player_control(cx, ph, x),
            Hit::QRow(i) => proto::send(&format!("jump {i}")),
            Hit::QRemove(i) => proto::send(&format!("remove {i}")),
            Hit::QClear => proto::send("clear"),
            Hit::QClose => {
                self.queue_open = false;
                self.relayout(cx);
            }
            Hit::Dlg(d) => self.dialog_press(cx, d, x),
            Hit::Modal => {}
        }
    }

    fn player_control(&mut self, cx: &mut Cx<Self>, ph: PHit, x: f32) {
        match ph {
            PHit::Play => proto::send("toggle"),
            PHit::Prev => proto::send("previous"),
            PHit::Next => proto::send("next"),
            PHit::Shuffle => proto::send("shuffle toggle"),
            PHit::Repeat => proto::send("repeat cycle"),
            PHit::Favorite => self.toggle_current_favorite(cx),
            PHit::Mute => proto::send("mute toggle"),
            PHit::Seek => {
                if self.ps.duration > 0.0 && !self.ps.live {
                    self.drag_to(cx, Drag::Seek(0.0), x);
                }
            }
            PHit::Volume => {
                self.drag = Some(Drag::Volume);
                self.drag_to(cx, Drag::Volume, x);
            }
            PHit::Queue => {
                self.now_open = false;
                self.queue_open = !self.queue_open;
                self.relayout(cx);
            }
            PHit::Loud => {
                self.vol_open = !self.vol_open;
                cx.mark(self.id);
            }
            PHit::Ground => {}
            PHit::Open => {
                self.vol_open = false;
                self.now_open = true;
                self.fx.reset();
                self.relayout(cx);
            }
            PHit::Close => {
                self.now_open = false;
                self.fx.reset();
                self.relayout(cx);
            }
        }
    }

    // ---------- pages ----------

    fn chip(&mut self, cx: &mut Cx<Self>, b: usize, i: usize, x: f32, y: f32) {
        lite_ui::app::trace_input(format_args!("acted chip {b} {i}"));
        let Some(Block::Chips(chips)) = self.blocks.get(b) else { return };
        let Some(c) = chips.get(i).cloned() else { return };
        let anchor = self.hits.iter().find(|(_, h)| *h == Hit::Chip(b as u16, i as u16)).map(|(r, _)| *r).unwrap_or((x, y, 1.0, 1.0));
        self.chip_act(cx, c.act, anchor);
    }

    /// Does what a chip stands for.
    fn chip_act(&mut self, cx: &mut Cx<Self>, act: ChipAct, anchor: R) {
        match act {
            ChipAct::RadioList(l) => {
                self.saved.radio.list = l;
                self.saved.radio.tag = None;
                self.query.clear();
                self.search.set("");
            }
            ChipAct::Country => {
                let r = anchor;
                let cur = model::radio_country(self);
                let mut entries = vec![Entry::Item(Item::new(COUNTRY_ID, t("plugin.music.radio.worldwide"), "ui/globe").checked(cur.is_empty()))];
                for (k, code) in model::RADIO_COUNTRIES.iter().enumerate() {
                    let mut it = Item { id: COUNTRY_ID + 1 + k as u32, label: code.to_string(), ..Item::default() };
                    it.checked = cur == *code;
                    entries.push(Entry::Item(it));
                }
                self.menu = Some((ContextMenu::open(&self.text, entries, r, (self.w, self.h)), MenuFor::Country));
                cx.mark(self.id);
                return;
            }
            ChipAct::Views(list) => {
                let entries = list.iter().enumerate().map(|(k, c)| Entry::Item(Item { id: SOURCE_ID + k as u32, label: c.label.clone(), checked: c.on, ..Item::default() })).collect();
                self.menu = Some((ContextMenu::open(&self.text, entries, anchor, (self.w, self.h)), MenuFor::Views(list.into_iter().map(|c| c.act).collect())));
                cx.mark(self.id);
                return;
            }
            ChipAct::Source => {
                let cur = self.saved.discover.source.clone();
                let entries = discover::sources(&self.db, USER)
                    .iter()
                    .enumerate()
                    .map(|(k, s)| Entry::Item(Item::new(SOURCE_ID + k as u32, s.name(), lite_ui::icons::name_of(model::source_icon(s.key())).unwrap_or("")).checked(s.key() == cur)))
                    .collect();
                self.menu = Some((ContextMenu::open(&self.text, entries, anchor, (self.w, self.h)), MenuFor::Source));
                cx.mark(self.id);
                return;
            }
            ChipAct::DSource(s) => {
                self.saved.discover.source = s.into();
                self.saved.discover.view = match s {
                    "archive" => "live",
                    _ => "trending",
                }
                .into();
            }
            ChipAct::DView(v) => self.saved.discover.view = v.into(),
        }
        self.save_state();
        self.scroll.reset();
        self.reload(cx);
    }

    /// What else can be done with all the songs of the page, under its button.
    fn page_menu(&mut self, cx: &mut Cx<Self>, button: u8) {
        let anchor = self.hits.iter().find(|(_, h)| *h == Hit::PageAct(0, button)).map(|(r, _)| *r).unwrap_or_default();
        let mut e = vec![item(Act::PlayNext), item(Act::AddToQueue)];
        if !model::page_songs(self).is_some_and(|s| s.1) {
            e.push(Entry::Submenu(Item::new(Act::AddToPlaylist as u32, Act::AddToPlaylist.label(), Act::AddToPlaylist.icon()), self.playlist_entries()));
        }
        self.menu = Some((ContextMenu::open(&self.text, e, anchor, (self.w, self.h)), MenuFor::Page));
        cx.mark(self.id);
    }

    /// What the tags control says: opens its menu, applies or clears a tag.
    fn tags_did(&mut self, cx: &mut Cx<Self>, took: Took) -> bool {
        if let Some(r) = took.mark {
            cx.mark_area(self.id, r);
        }
        match took.event {
            Some(TagEvent::Open) => {
                self.blur_search(cx);
                let at = self.top.rect_of(Hit::Act(Act::Tags)).or_else(|| self.top.bar.hits().find(|(_, k)| k.is_none()).map(|(r, _)| r)).unwrap_or((self.w - 60.0, 10.0, 34.0, 34.0));
                self.tags.open(&self.text, (self.w, self.h), Some(at), model::tag_groups(self.saved.section), &self.query);
                cx.mark(self.id);
            }
            Some(TagEvent::Apply(t)) => self.use_tag(cx, &t, true),
            Some(TagEvent::Clear(t)) => self.use_tag(cx, &t, false),
            Some(TagEvent::Changed) => self.relayout(cx),
            Some(TagEvent::Extra(..)) | None => {}
        }
        took.used
    }

    fn use_tag(&mut self, cx: &mut Cx<Self>, t: &Tag, on: bool) {
        if let Some(q) = t.text() {
            self.search.set(if on { q } else { "" });
            self.run_search(cx);
            self.relayout(cx);
        } else if let Some(s) = model::use_tag(self, &t.id, on) {
            self.set_section(cx, s);
        }
    }

    fn card(&mut self, cx: &mut Cx<Self>, b: usize, i: usize) {
        let (cards, all) = match self.blocks.get(b) {
            Some(Block::Shelf { cards, .. } | Block::Grid { cards, .. }) => (cards, cards.clone()),
            _ => return,
        };
        let Some(c) = cards.get(i).cloned() else { return };
        match c.kind {
            CardKind::Album => self.open_detail(cx, Detail::Album { name: c.key, artist: c.key2 }),
            CardKind::Artist => self.open_detail(cx, Detail::Artist(c.key)),
            CardKind::Genre => self.open_detail(cx, Detail::Genre(c.key)),
            CardKind::Playlist => self.open_detail(cx, Detail::Playlist { id: c.key, name: c.title }),
            CardKind::Station => {
                if let Some(s) = c.station {
                    self.play_station(&s);
                }
            }
            CardKind::DTrack => {
                let tracks: Vec<&model::Card> = all.iter().filter(|c| c.kind == CardKind::DTrack).collect();
                let start = tracks.iter().position(|x| x.key == c.key).unwrap_or(0);
                let ids = tracks.iter().map(|c| c.key.clone()).collect();
                self.resolve(ids, Then::Load { start, shuffle: false });
            }
            CardKind::DColl => self.open_detail(cx, Detail::Collection { id: c.key, title: c.title }),
        }
    }

    /// The ids a menu acts on, and whether they are Discover ids.
    fn menu_songs(&self, w: &MenuFor) -> (Vec<String>, bool) {
        match w {
            MenuFor::Song(b, i) => match model::block_songs(self, *b as usize) {
                Some((list, disc)) => (list.get(*i as usize).map(|s| vec![s.id.clone()]).unwrap_or_default(), disc),
                None => (Vec::new(), false),
            },
            MenuFor::Card(b, i) => {
                let Some(Block::Shelf { cards, .. } | Block::Grid { cards, .. }) = self.blocks.get(*b as usize) else { return (Vec::new(), false) };
                let Some(c) = cards.get(*i as usize) else { return (Vec::new(), false) };
                match c.kind {
                    CardKind::DTrack | CardKind::DColl => (vec![c.key.clone()], true),
                    CardKind::Album => (library::album_tracks(&self.db, USER, &c.key, Some(c.key2.as_str()).filter(|s| !s.is_empty())).unwrap_or_default().into_iter().map(|t| t.id).collect(), false),
                    CardKind::Artist => (library::tracks(&self.db, USER, &library::TrackFilter { artist: Some(c.key.clone()), sort: Some("album".into()), limit: Some(5000), ..Default::default() }).unwrap_or_default().into_iter().map(|t| t.id).collect(), false),
                    CardKind::Genre => (library::tracks(&self.db, USER, &library::TrackFilter { genre: Some(c.key.clone()), limit: Some(5000), ..Default::default() }).unwrap_or_default().into_iter().map(|t| t.id).collect(), false),
                    CardKind::Playlist => (store::playlist_track_ids(&self.db, &c.key).unwrap_or_default(), false),
                    _ => (Vec::new(), false),
                }
            }
            MenuFor::Page => model::page_songs(self).unwrap_or_default(),
            _ => (Vec::new(), false),
        }
    }

    fn playlist_entries(&self) -> Vec<Entry> {
        let mut v = vec![Entry::Item(Item::new(PLAYLIST_ID, t("plugin.music.playlist.new"), "ui/plus")), Entry::Separator];
        if let Some(a) = store::playlists(&self.db, USER).ok().and_then(|v| v.as_array().cloned()) {
            for (k, p) in a.iter().enumerate().take(40) {
                v.push(Entry::Item(Item::new(PLAYLIST_ID + 1 + k as u32, p["name"].as_str().unwrap_or(""), "ui/list-ordered")));
            }
        }
        v
    }

    fn song_menu(&mut self, cx: &mut Cx<Self>, b: u16, i: u32, anchor: R) {
        let Some((list, disc)) = model::block_songs(self, b as usize) else { return };
        let Some(s) = list.get(i as usize).cloned() else { return };
        let in_playlist = matches!(self.blocks.get(b as usize), Some(Block::Songs { playlist: Some(_), .. }));
        let mut e = vec![Entry::Heading(s.title.clone()), item(Act::Play), item(Act::PlayNext), item(Act::AddToQueue)];
        if !disc {
            e.push(Entry::Submenu(Item::new(Act::AddToPlaylist as u32, Act::AddToPlaylist.label(), Act::AddToPlaylist.icon()), self.playlist_entries()));
            e.push(Entry::Separator);
            if !s.album.is_empty() {
                e.push(item(Act::GoAlbum));
            }
            if !s.artist.is_empty() {
                e.push(item(Act::GoArtist));
            }
            e.push(item(if s.fav { Act::Unfavorite } else { Act::Favorite }));
            if in_playlist {
                e.push(item(Act::RemoveFromPlaylist));
            }
        } else {
            e.push(item(Act::Favorite));
            e.push(Entry::Separator);
            if s.downloadable {
                e.push(item(Act::Download));
            }
            if !s.page_url.is_empty() {
                e.push(item(Act::SourcePage));
            }
        }
        self.menu = Some((ContextMenu::open(&self.text, e, anchor, (self.w, self.h)), MenuFor::Song(b, i)));
        cx.mark(self.id);
    }

    fn card_menu(&mut self, cx: &mut Cx<Self>, b: u16, i: u32, anchor: R) {
        let Some(Block::Shelf { cards, .. } | Block::Grid { cards, .. }) = self.blocks.get(b as usize) else { return };
        let Some(c) = cards.get(i as usize).cloned() else { return };
        let mut e = vec![Entry::Heading(c.title.clone())];
        match c.kind {
            CardKind::Station => {
                let fav = self.fav_stations.contains(&c.key);
                e.push(item(Act::Play));
                e.push(item(if fav { Act::Unfavorite } else { Act::Favorite }));
            }
            CardKind::DTrack => {
                e.extend([item(Act::Play), item(Act::PlayNext), item(Act::AddToQueue), item(Act::Favorite)]);
                if let Some(d) = self.dtracks.iter().find(|d| d.id == c.key) {
                    if discover::may_download(d) {
                        e.push(item(Act::Download));
                    }
                    if !d.page_url.is_empty() {
                        e.push(item(Act::SourcePage));
                    }
                }
            }
            CardKind::DColl => {
                e.extend([item(Act::Play), item(Act::ShuffleAll), item(Act::AddToQueue)]);
                if self.dcolls.iter().any(|d| d.id == c.key && !d.page_url.is_empty()) {
                    e.push(item(Act::SourcePage));
                }
            }
            CardKind::Playlist => {
                e.extend([item(Act::Play), item(Act::ShuffleAll), item(Act::PlayNext), item(Act::AddToQueue), Entry::Separator, item(Act::RenamePlaylist), item(Act::DeletePlaylist)]);
            }
            _ => {
                e.extend([item(Act::Play), item(Act::ShuffleAll), item(Act::PlayNext), item(Act::AddToQueue)]);
                e.push(Entry::Submenu(Item::new(Act::AddToPlaylist as u32, Act::AddToPlaylist.label(), Act::AddToPlaylist.icon()), self.playlist_entries()));
            }
        }
        self.menu = Some((ContextMenu::open(&self.text, e, anchor, (self.w, self.h)), MenuFor::Card(b, i)));
        cx.mark(self.id);
    }

    fn queue_menu(&mut self, cx: &mut Cx<Self>, i: u32, anchor: R) {
        let e = vec![item(Act::Play), item(Act::QueueUp), item(Act::QueueDown), item(Act::QueueRemove)];
        self.menu = Some((ContextMenu::open(&self.text, e, anchor, (self.w, self.h)), MenuFor::Queue(i)));
        cx.mark(self.id);
    }

    fn menu_command(&mut self, cx: &mut Cx<Self>, id: u32, w: MenuFor) {
        if let MenuFor::Source = w {
            let list = discover::sources(&self.db, USER);
            if let Some(s) = list.get(id.wrapping_sub(SOURCE_ID) as usize) {
                return self.chip_act(cx, ChipAct::DSource(s.key()), (0.0, 0.0, 1.0, 1.0));
            }
            return;
        }
        if let MenuFor::Views(list) = w {
            if let Some(a) = list.into_iter().nth(id.wrapping_sub(SOURCE_ID) as usize) {
                self.chip_act(cx, a, (0.0, 0.0, 1.0, 1.0));
            }
            return;
        }
        if let MenuFor::Country = w {
            self.saved.radio.country = if id == COUNTRY_ID { "*".into() } else { model::RADIO_COUNTRIES.get((id - COUNTRY_ID - 1) as usize).map(|c| c.to_string()).unwrap_or_default() };
            self.save_state();
            self.scroll.reset();
            return self.reload(cx);
        }
        if let MenuFor::Queue(i) = w {
            match act_of(id) {
                Some(Act::Play) => proto::send(&format!("jump {i}")),
                Some(Act::QueueUp) if i > 0 => proto::send(&format!("move {i} {}", i - 1)),
                Some(Act::QueueDown) => proto::send(&format!("move {i} {}", i + 1)),
                Some(Act::QueueRemove) => proto::send(&format!("remove {i}")),
                _ => {}
            }
            return;
        }
        // Stations.
        if let MenuFor::Card(b, i) = &w {
            if let Some(Block::Shelf { cards, .. } | Block::Grid { cards, .. }) = self.blocks.get(*b as usize) {
                if let Some(s) = cards.get(*i as usize).and_then(|c| c.station.clone()) {
                    match act_of(id) {
                        Some(Act::Play) => self.play_station(&s),
                        Some(Act::Favorite | Act::Unfavorite) => self.toggle_station_favorite(cx, &s),
                        _ => {}
                    }
                    return;
                }
            }
        }
        let (ids, disc) = self.menu_songs(&w);
        if id >= PLAYLIST_ID {
            if disc || ids.is_empty() {
                return;
            }
            if id == PLAYLIST_ID {
                return self.prompt_new_playlist(cx, ids);
            }
            let k = (id - PLAYLIST_ID - 1) as usize;
            if let Some(p) = store::playlists(&self.db, USER).ok().and_then(|v| v.as_array().and_then(|a| a.get(k).cloned())) {
                let pid = p["id"].as_str().unwrap_or("").to_string();
                if store::add_to_playlist(&self.db, USER, &pid, &ids, None).is_ok() {
                    self.toast(lite_ui::i18n::tf("plugin.music.toast.addedTo", &[("name", p["name"].as_str().unwrap_or(""))]), false);
                }
            }
            return;
        }
        let Some(a) = act_of(id) else { return };
        let card = match &w {
            MenuFor::Card(b, i) => match self.blocks.get(*b as usize) {
                Some(Block::Shelf { cards, .. } | Block::Grid { cards, .. }) => cards.get(*i as usize).cloned(),
                _ => None,
            },
            _ => None,
        };
        let song = match &w {
            MenuFor::Song(b, i) => model::block_songs(self, *b as usize).and_then(|(l, _)| l.get(*i as usize).cloned()),
            _ => None,
        };
        match a {
            Act::Play | Act::ShuffleAll => {
                let shuffle = a == Act::ShuffleAll;
                if disc {
                    self.resolve(ids, Then::Load { start: 0, shuffle });
                } else {
                    self.play_ids(&ids, 0, shuffle);
                }
            }
            Act::PlayNext | Act::AddToQueue => {
                let pos = if a == Act::PlayNext { "next" } else { "end" };
                if disc {
                    self.resolve(ids, Then::Enqueue(pos));
                } else {
                    self.enqueue_ids(&ids, a == Act::PlayNext);
                }
            }
            Act::Favorite | Act::Unfavorite => {
                if disc {
                    self.resolve(ids, Then::Favorite(true));
                } else {
                    self.set_favorite(cx, &ids, a == Act::Favorite);
                }
            }
            Act::GoAlbum => {
                if let Some(s) = song {
                    self.open_detail(cx, Detail::Album { name: s.album, artist: s.album_artist });
                }
            }
            Act::GoArtist => {
                if let Some(s) = song {
                    let artist = if s.album_artist.is_empty() { s.artist } else { s.album_artist };
                    self.open_detail(cx, Detail::Artist(artist));
                }
            }
            Act::RemoveFromPlaylist => {
                if let (Some(Detail::Playlist { id: pid, .. }), MenuFor::Song(_, i)) = (self.trail.last().cloned(), &w) {
                    if store::remove_from_playlist(&self.db, USER, &pid, &[*i as usize], &[]).is_ok() {
                        self.reload(cx);
                    }
                }
            }
            Act::Download => {
                if let Some(id) = ids.first().cloned() {
                    self.toast(t("plugin.music.discover.downloading"), false);
                    if let Some(n) = &mut self.net {
                        n.send(Job::Download(id));
                    }
                }
            }
            Act::SourcePage => {
                let url = song.map(|s| s.page_url).or_else(|| card.as_ref().and_then(|c| self.dtracks.iter().find(|d| d.id == c.key).map(|d| d.page_url.clone()).or_else(|| self.dcolls.iter().find(|d| d.id == c.key).map(|d| d.page_url.clone()))));
                if let Some(u) = url {
                    open_link(&u);
                }
            }
            Act::RenamePlaylist | Act::DeletePlaylist => {
                if let Some(c) = card {
                    self.playlist_act(cx, a, c.key, c.title);
                }
            }
            _ => {}
        }
    }

    fn playlist_act(&mut self, cx: &mut Cx<Self>, a: Act, id: String, name: String) {
        if a == Act::RenamePlaylist {
            let mut p = Prompt::new(t("plugin.music.playlist.namePrompt").into(), &name, t("plugin.music.playlist.rename"), t("plugin.music.action.close"));
            p.layout(&self.text, self.w, self.h);
            self.dialog = Some(Dialog::Prompt(p, PromptFor::RenamePlaylist(id)));
        } else {
            let mut c = Confirm::new(lite_ui::i18n::tf("plugin.music.playlist.deleteConfirm", &[("name", &name)]), t("plugin.music.playlist.delete"), t("plugin.music.action.close"), true);
            c.layout(&self.text, self.w, self.h);
            self.dialog = Some(Dialog::Confirm(c, ConfirmFor::DeletePlaylist(id)));
        }
        cx.mark(self.id);
    }

    fn prompt_new_playlist(&mut self, cx: &mut Cx<Self>, ids: Vec<String>) {
        let mut p = Prompt::new(t("plugin.music.playlist.namePrompt").into(), "", t("plugin.music.playlist.new"), t("plugin.music.action.close"));
        p.layout(&self.text, self.w, self.h);
        self.dialog = Some(Dialog::Prompt(p, PromptFor::NewPlaylist(ids)));
        cx.mark(self.id);
    }

    /// A command of a bar or a page head.
    pub fn act(&mut self, cx: &mut Cx<Self>, a: Act) {
        match a {
            Act::Rescan | Act::FullRescan => {
                if let Some(ix) = &mut self.indexer {
                    ix.send(indexer::Cmd::Scan(a == Act::FullRescan));
                }
                self.toast(t("plugin.music.toast.scanStarted"), false);
            }
            Act::Settings => self.open_settings(cx),
            Act::Queue => {
                self.queue_open = !self.queue_open;
                self.now_open = false;
                self.relayout(cx);
            }
            Act::PlayAll | Act::ShuffleAll => {
                if let Some((ids, disc)) = model::page_songs(self) {
                    let shuffle = a == Act::ShuffleAll;
                    if disc {
                        self.resolve(ids, Then::Load { start: 0, shuffle });
                    } else {
                        self.play_ids(&ids, 0, shuffle);
                    }
                }
            }
            Act::NewPlaylist => self.prompt_new_playlist(cx, Vec::new()),
            Act::Tags => {
                self.tags_did(cx, Took { used: true, event: Some(TagEvent::Open), mark: None });
            }
            // On a page's head: all its songs.
            Act::Favorite => {
                if let Some((ids, disc)) = model::page_songs(self) {
                    if disc {
                        self.resolve(ids, Then::Favorite(true));
                    } else {
                        let on = !model::all_fav(self);
                        self.set_favorite(cx, &ids, on);
                    }
                }
            }
            Act::RenamePlaylist | Act::DeletePlaylist => {
                if let Some(Detail::Playlist { id, name }) = self.trail.last().cloned() {
                    self.playlist_act(cx, a, id, name);
                }
            }
            _ => {}
        }
    }

    // ---------- dialogs ----------

    pub fn layout_dialogs(&mut self) {
        let (w, h) = (self.w, self.h);
        match &mut self.dialog {
            Some(Dialog::Confirm(c, _)) => c.layout(&self.text, w, h),
            Some(Dialog::Prompt(p, _)) => p.layout(&self.text, w, h),
            Some(Dialog::Settings(s)) => view::place_settings(&self.text, (w, h), s),
            None => {}
        }
    }

    pub fn open_settings(&mut self, cx: &mut Cx<Self>) {
        let v = library::folders_json(&self.db, USER, &self.home);
        let folders = v["folders"].as_array().map(|a| a.iter().map(|f| FolderRow { path: f["path"].as_str().unwrap_or("").into(), display: f["display"].as_str().unwrap_or("").into(), missing: f["exists"] == false }).collect()).unwrap_or_default();
        let online = library::online_lookup(&self.db, USER);
        let mut jamendo = TextField::new(&discover::jamendo_key(&self.db, USER).unwrap_or_default());
        jamendo.max_len = 64;
        let mut s = Settings { modal: Modal::place((self.w, self.h), true, 100.0), folders, online, online_row: ToggleRow::new(t("plugin.music.settings.online"), t("plugin.music.settings.onlineHint")), jamendo };
        view::place_settings(&self.text, (self.w, self.h), &mut s);
        self.dialog = Some(Dialog::Settings(Box::new(s)));
        cx.mark(self.id);
    }

    fn save_folders(&mut self, cx: &mut Cx<Self>, list: Vec<String>) {
        match library::set_folders(&self.db, USER, &self.home, &list) {
            Ok(_) => {
                if let Some(ix) = &mut self.indexer {
                    ix.send(indexer::Cmd::Roots);
                }
                self.open_settings(cx);
                self.reload(cx);
            }
            Err(e) => self.toast(e.to_string(), true),
        }
    }

    fn dialog_press(&mut self, cx: &mut Cx<Self>, d: DHit, x: f32) {
        match d {
            DHit::Cancel | DHit::Close | DHit::Outside => {
                if let Some(Dialog::Settings(s)) = &self.dialog {
                    if s.jamendo.text().trim() != discover::jamendo_key(&self.db, USER).unwrap_or_default() && s.jamendo.text().trim().is_empty() {
                        // Leaving an emptied field keeps the saved key.
                    }
                }
                self.dialog = None;
                self.fx.reset();
                cx.mark(self.id);
            }
            DHit::Ok => match self.dialog.take() {
                Some(Dialog::Confirm(_, what)) => {
                    cx.mark(self.id);
                    self.confirmed(cx, what);
                }
                Some(Dialog::Prompt(p, what)) => {
                    let v = p.value().to_string();
                    cx.mark(self.id);
                    self.prompted(cx, what, v);
                }
                other => self.dialog = other,
            },
            DHit::FolderRemove(i) => {
                if let Some(Dialog::Settings(s)) = &self.dialog {
                    let list: Vec<String> = s.folders.iter().enumerate().filter(|(k, _)| *k != i as usize).map(|(_, f)| f.path.clone()).collect();
                    self.save_folders(cx, list);
                }
            }
            DHit::AddFolder => {
                let mut fc = FileChooser::open(Options::folder().title(t("plugin.music.settings.add")).start(self.home.clone()));
                fc.layout(&self.text, self.w, self.h);
                self.chooser = Some(fc);
                cx.mark(self.id);
            }
            DHit::Online => {
                if let Some(Dialog::Settings(s)) = &mut self.dialog {
                    s.online = !s.online;
                    let _ = library::set_setting(&self.db, USER, "online_lookup", if s.online { "1" } else { "0" });
                    cx.mark(self.id);
                }
            }
            DHit::JamendoField => {
                let text = &self.text;
                if let Some(Dialog::Settings(s)) = &mut self.dialog {
                    s.jamendo.focused = true;
                    let r = view::settings_parts(text, s).field;
                    s.jamendo.click(text, r, x, 14.0);
                    cx.mark(self.id);
                }
            }
            DHit::JamendoSave => self.save_jamendo(cx),
        }
    }

    fn save_jamendo(&mut self, cx: &mut Cx<Self>) {
        let Some(Dialog::Settings(s)) = &mut self.dialog else { return };
        let key = s.jamendo.text().trim().to_string();
        s.jamendo.focused = false;
        let res = if key.is_empty() {
            self.db.execute("DELETE FROM music_settings WHERE user_id = ?1 AND key = ?2", &[lite_compat::DbValue::text(USER), lite_compat::DbValue::text(discover::jamendo::SETTING)]).map(|_| ())
        } else if discover::jamendo::valid_key(&key) {
            library::set_setting(&self.db, USER, discover::jamendo::SETTING, &key)
        } else {
            self.toast(t("plugin.music.settings.jamendoBad"), true);
            return;
        };
        match res {
            Ok(()) => self.toast(if key.is_empty() { t("plugin.music.settings.jamendoRemoved") } else { t("plugin.music.settings.jamendoSaved") }, false),
            Err(_) => self.toast(t("plugin.music.toast.failed"), true),
        }
        cx.mark(self.id);
        if self.saved.section == Section::Discover {
            self.reload(cx);
        }
    }

    fn confirmed(&mut self, cx: &mut Cx<Self>, what: ConfirmFor) {
        match what {
            ConfirmFor::DeletePlaylist(id) => {
                if store::delete_playlist(&self.db, USER, &id).is_ok() {
                    if matches!(self.trail.last(), Some(Detail::Playlist { id: d, .. }) if *d == id) {
                        self.trail.pop();
                    }
                    self.reload(cx);
                }
            }
        }
    }

    fn prompted(&mut self, cx: &mut Cx<Self>, what: PromptFor, v: String) {
        let name = v.trim().to_string();
        if name.is_empty() {
            return;
        }
        match what {
            PromptFor::NewPlaylist(ids) => match store::create_playlist(&self.db, USER, &name, &ids) {
                Ok(_) => {
                    self.toast(lite_ui::i18n::tf("plugin.music.toast.playlistCreated", &[("name", &name)]), false);
                    if self.saved.section == Section::Library && self.saved.lib == LibView::Playlists {
                        self.reload(cx);
                    }
                }
                Err(e) => self.toast(e.to_string(), true),
            },
            PromptFor::RenamePlaylist(id) => {
                if store::rename_playlist(&self.db, USER, &id, &name).is_ok() {
                    if let Some(Detail::Playlist { id: d, name: n }) = self.trail.last_mut() {
                        if *d == id {
                            *n = name.clone();
                        }
                    }
                    self.reload(cx);
                }
            }
        }
    }

    pub fn chooser_event(&mut self, cx: &mut Cx<Self>, ev: ChooserEvent) {
        match ev {
            ChooserEvent::None => {}
            ChooserEvent::Repaint(Some(r)) => cx.mark_area(self.id, r),
            ChooserEvent::Repaint(None) => cx.mark(self.id),
            ChooserEvent::Cancel => {
                self.chooser = None;
                self.fx.reset();
                cx.mark(self.id);
            }
            ChooserEvent::Chosen(paths) => {
                self.chooser = None;
                self.fx.reset();
                if let (Some(dir), Some(Dialog::Settings(s))) = (paths.first(), &self.dialog) {
                    let mut list: Vec<String> = s.folders.iter().map(|f| f.path.clone()).collect();
                    list.push(dir.to_string_lossy().into_owned());
                    self.save_folders(cx, list);
                }
                cx.mark(self.id);
            }
        }
    }

    // ---------- keys ----------

    pub fn on_key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if let Some(fc) = &mut self.chooser {
            let e = fc.key(k);
            return self.chooser_event(cx, e);
        }
        if let Some(took) = self.tags.key(k) {
            self.tags_did(cx, took);
            return;
        }
        if self.menu.is_some() {
            if k.code == code::ESC {
                if let Some((m, _)) = self.menu.take() {
                    cx.mark_area(self.id, inflate(m.area(), 16.0));
                }
            }
            return;
        }
        if let Some(d) = self.dialog.take() {
            match d {
                Dialog::Prompt(mut p, what) => match p.key(k) {
                    DialogEvent::Submit => {
                        let v = p.value().to_string();
                        cx.mark(self.id);
                        self.prompted(cx, what, v);
                    }
                    DialogEvent::Cancel => cx.mark(self.id),
                    _ => {
                        self.dialog = Some(Dialog::Prompt(p, what));
                        cx.mark(self.id);
                    }
                },
                Dialog::Confirm(c, what) => match k.code {
                    code::ENTER => {
                        cx.mark(self.id);
                        self.confirmed(cx, what);
                    }
                    code::ESC => cx.mark(self.id),
                    _ => self.dialog = Some(Dialog::Confirm(c, what)),
                },
                Dialog::Settings(mut s) => {
                    if k.code == code::ESC {
                        cx.mark(self.id);
                    } else if s.jamendo.focused {
                        let ev = s.jamendo.key(k);
                        self.dialog = Some(Dialog::Settings(s));
                        if ev == FieldEvent::Submit {
                            self.save_jamendo(cx);
                        }
                        cx.mark(self.id);
                    } else {
                        self.dialog = Some(Dialog::Settings(s));
                    }
                }
            }
            return;
        }
        if self.search.focused {
            match k.code {
                code::ESC => {
                    self.search.focused = false;
                    if !self.search.is_empty() {
                        self.search.set("");
                        self.run_search(cx);
                    }
                    self.relayout(cx);
                }
                _ => match self.search.key(k) {
                    FieldEvent::Changed => {
                        self.search_due = Some(Instant::now() + SEARCH_DELAY);
                        cx.mark_area(self.id, self.lay.search);
                    }
                    FieldEvent::Submit => {
                        self.search_due = None;
                        self.run_search(cx);
                    }
                    FieldEvent::Moved => cx.mark_area(self.id, self.lay.search),
                    FieldEvent::Ignored => {}
                },
            }
            return;
        }
        let ctrl = cx.modifiers().0;
        match k.code {
            code::ESC if self.vol_open => {
                self.vol_open = false;
                cx.mark(self.id);
            }
            code::ESC | code::BACKSPACE => {
                self.back(cx);
            }
            code::RIGHT if ctrl => proto::send("next"),
            code::LEFT if ctrl => proto::send("previous"),
            code::RIGHT => proto::send("seek +10"),
            code::LEFT => proto::send("seek -10"),
            code::UP if ctrl => proto::send("volume +5"),
            code::DOWN if ctrl => proto::send("volume -5"),
            code::PAGE_DOWN | code::DOWN => {
                let d = if k.code == code::DOWN { 60.0 } else { self.lay.body.3 * 0.9 };
                if self.scroll.by(d) {
                    self.mark_scrolled(cx);
                }
            }
            code::PAGE_UP | code::UP => {
                let d = if k.code == code::UP { 60.0 } else { self.lay.body.3 * 0.9 };
                if self.scroll.by(-d) {
                    self.mark_scrolled(cx);
                }
            }
            _ => {
                if ctrl && k.letter == Some('f') {
                    self.search.focused = true;
                    self.relayout(cx);
                } else if ctrl && k.letter == Some('q') {
                    cx.quit();
                } else if !ctrl && k.ch == Some(' ') {
                    proto::send("toggle");
                }
            }
        }
    }

    // ---------- debug (screenshot tests) ----------

    /// `debug section <home|library|radio|discover>`, `debug lib <view>`,
    /// `debug album <name>|<artist>`, `debug artist <name>`, `debug search <q>`,
    /// `debug now`, `debug queue`, `debug settings`, `debug menu <block> <row>`,
    /// `debug scroll <dy>`, `debug hero <i>`, `debug click <x> <y>`,
    /// `debug rclick <x> <y>`, `debug tags`, `debug discover <source> [view]
    /// [genre] [mood]`, `debug wheel <x> <y> <dy>`, `debug drag <x0> <y> <x1>`,
    /// `debug hits` (prints the clickable areas, for the click tests).
    pub fn debug(&mut self, cx: &mut Cx<Self>, d: &str) {
        let (verb, arg) = d.split_once(' ').unwrap_or((d, ""));
        match verb {
            "hits" => {
                for (r, h) in &self.hits {
                    eprintln!("lite-music hit {h:?} {} {} {} {}", r.0, r.1, r.2, r.3);
                }
            }
            "section" => {
                if let Some((s, _, _)) = SECTIONS.iter().find(|s| s.2.ends_with(arg)) {
                    self.set_section(cx, *s);
                }
            }
            "lib" => {
                if let Some((v, _, _)) = LIB_VIEWS.iter().find(|v| v.2.ends_with(arg)) {
                    self.set_lib_view(cx, *v);
                }
            }
            "album" => {
                let (name, artist) = arg.split_once('|').unwrap_or((arg, ""));
                self.open_detail(cx, Detail::Album { name: name.into(), artist: artist.into() });
            }
            "artist" => self.open_detail(cx, Detail::Artist(arg.into())),
            "search" => {
                self.search.set(arg);
                self.run_search(cx);
            }
            "now" => {
                self.now_open = arg != "off";
                self.relayout(cx);
            }
            "queue" => {
                self.queue_open = arg != "off";
                self.relayout(cx);
            }
            "settings" => self.open_settings(cx),
            "tags" => {
                self.tags_did(cx, Took { used: true, event: Some(TagEvent::Open), mark: None });
            }
            "discover" => {
                // `debug discover <source> [view] [genre] [mood]` (`-` for none).
                let mut it = arg.split_whitespace();
                let mut d = crate::DiscoverState::default();
                let some = |v: Option<&str>| v.filter(|v| *v != "-").map(str::to_string);
                d.source = it.next().unwrap_or("audius").into();
                d.view = it.next().unwrap_or(if d.source == "archive" { "live" } else { "trending" }).into();
                d.genre = some(it.next());
                d.mood = some(it.next());
                self.saved.discover = d;
                self.set_section(cx, Section::Discover);
            }
            "radio" => {
                self.saved.radio.list = match arg {
                    "favorites" => RadioList::Favorites,
                    "recent" => RadioList::Recent,
                    _ => RadioList::Popular,
                };
                self.set_section(cx, Section::Radio);
            }
            "menu" => {
                let mut it = arg.split_whitespace().filter_map(|s| s.parse::<u32>().ok());
                let (b, i) = (it.next().unwrap_or(0), it.next().unwrap_or(0));
                let r = (self.w / 2.0, self.h / 3.0, 1.0, 1.0);
                if matches!(self.blocks.get(b as usize), Some(Block::Songs { .. })) {
                    self.song_menu(cx, b as u16, i, r);
                } else {
                    self.card_menu(cx, b as u16, i, r);
                }
            }
            "scroll" => {
                if self.scroll.by(arg.parse().unwrap_or(400.0)) {
                    self.mark_scrolled(cx);
                }
            }
            "click" | "rclick" => {
                // A synthetic click (headless compositors have no pointer).
                let mut it = arg.split_whitespace().filter_map(|s| s.parse::<f32>().ok());
                let (x, y) = (it.next().unwrap_or(0.0), it.next().unwrap_or(0.0));
                let button = if verb == "rclick" { BTN_RIGHT } else { BTN_LEFT };
                let id = self.id;
                self.on_pointer(cx, id, Pointer::Motion { x, y });
                self.on_pointer(cx, id, Pointer::Press { button, x, y });
                self.on_pointer(cx, id, Pointer::Release { button, x, y });
            }
            "wheel" => {
                // `debug wheel <x> <y> <dy>`: a wheel move with the pointer there.
                let mut it = arg.split_whitespace().filter_map(|s| s.parse::<f32>().ok());
                let (x, y, dy) = (it.next().unwrap_or(0.0), it.next().unwrap_or(0.0), it.next().unwrap_or(0.0));
                let id = self.id;
                self.on_pointer(cx, id, Pointer::Motion { x, y });
                self.on_pointer(cx, id, Pointer::Scroll { dy });
            }
            "drag" => {
                // `debug drag <x0> <y> <x1>`: a press, a move sideways, a release.
                let mut it = arg.split_whitespace().filter_map(|s| s.parse::<f32>().ok());
                let (x0, y, x1) = (it.next().unwrap_or(0.0), it.next().unwrap_or(0.0), it.next().unwrap_or(0.0));
                let id = self.id;
                self.on_pointer(cx, id, Pointer::Motion { x: x0, y });
                self.on_pointer(cx, id, Pointer::Press { button: BTN_LEFT, x: x0, y });
                self.on_pointer(cx, id, Pointer::Motion { x: x1, y });
                self.on_pointer(cx, id, Pointer::Release { button: BTN_LEFT, x: x1, y });
            }
            "hero" => {
                self.hero = arg.parse().unwrap_or(0);
                self.relayout(cx);
            }
            _ => {}
        }
    }
}
