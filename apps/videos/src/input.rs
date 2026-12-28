//! What the window does with the pointer, the keys and the bus: the bars,
//! the rail, the cards and chips of a page, the player's controls (a press
//! on the progress bar or the volume seeks or sets while dragging), the
//! menus, the dialogs, the MCP server's `play` and `control` messages and
//! the `debug …` messages of the tests.

use std::time::Instant;

use lite_ui::app::{Cx, Id, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::dialog::{Confirm, DialogEvent, Prompt};
use lite_ui::field::FieldEvent;
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Options};
use lite_ui::geom::{inflate, inside};
use lite_ui::menu::{Click, ContextMenu, Entry, Item as MItem};
use lite_ui::overlay::Modal;
use lite_ui::{i18n, keys::code, Key, R};
use lite_videos_core::discover::Source;
use lite_videos_core::library::{self, Item};
use lite_videos_core::{store, ytdlp};
use serde_json::Value;

use lite_ui::pinned::{Tag, TagEvent, Took};

use crate::model::{self, Block, ChipAct, Payload};
use crate::net::{Job, Then};
use crate::player::PHit;
use crate::{t, view, Act, ConfirmFor, DHit, Detail, Dialog, FolderRow, Hit, MenuFor, PromptFor, Section, Settings, ToolState, Videos, ACTS, LIB_VIEWS, SEARCH_DELAY, SECTIONS, USER};

fn act_of(id: u32) -> Option<Act> {
    ACTS.get(id as usize).copied()
}

fn act_id(a: Act) -> u32 {
    ACTS.iter().position(|x| *x == a).unwrap_or(0) as u32
}

fn item(a: Act) -> Entry {
    let mut it = MItem::new(act_id(a), a.label(), a.icon());
    it.danger = a.danger();
    Entry::Item(it)
}

/// Menu ids of the lists in "Add to list" (the first is "New list").
const LIST_ID: u32 = 1000;
const SOURCE_ID: u32 = 3000;
/// The library's views among the lines of chips.
const VIEWS: u16 = u16::MAX;

/// What yt-dlp the settings show.
pub fn tool_state() -> ToolState {
    match ytdlp::locate() {
        Some(p) => ToolState::Found { version: ytdlp::version().unwrap_or_default(), own: ytdlp::is_own(&p) },
        None => ToolState::Missing,
    }
}

pub fn add_to_later(m: &mut Videos, ids: &[String]) {
    if let Ok(id) = store::later_id(&m.db, USER) {
        if store::add(&m.db, USER, &id, ids).is_ok() {
            m.toast(t("plugin.videos.toast.later"), false);
            crate::notify_widgets();
        }
    }
}

pub fn add_to_list(m: &mut Videos, list: &str, ids: &[String]) {
    let name = store::info(&m.db, USER, list).map(|(n, _)| n).unwrap_or_default();
    if store::add(&m.db, USER, list, ids).is_ok() {
        m.toast(i18n::tf("plugin.videos.toast.addedTo", &[("name", &name)]), false);
    }
}

/// `["a","b"]` or `"a,b"` → ids.
fn ids_of(v: &Value, key: &str) -> Vec<String> {
    match v.get(key) {
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Some(Value::String(s)) => s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

/// A bus message or a command line (`main`'s): `show`, `refresh`, `scan [full]`,
/// `open <json paths>`, `play <json>`, `control <json>`, `debug …`.
pub fn command(m: &mut Videos, cx: &mut Cx<Videos>, msg: &str) {
    let (verb, rest) = msg.split_once(' ').unwrap_or((msg, ""));
    match verb {
        "pins" => {
            m.tags.reload();
            m.relayout(cx);
        }
        "refresh" => {
            if !m.playing_page() {
                m.reload(cx);
            }
        }
        // The picture for the dock is made.
        "told" => m.write_state(),
        "scan" => m.start_scan(rest == "full"),
        "open" => {
            let paths: Vec<String> = serde_json::from_str(rest).unwrap_or_else(|_| vec![rest.to_string()]);
            if let Some(n) = &mut m.net {
                n.send(Job::Open(paths));
            }
        }
        "play" => {
            let v: Value = serde_json::from_str(rest).unwrap_or(Value::Null);
            let ids = ids_of(&v, "video_ids");
            let items = library::by_ids(&m.db, USER, &ids).unwrap_or_default();
            let start = v["start"].as_u64().unwrap_or(0) as usize;
            let at = v["start_at_s"].as_f64();
            m.play_items(cx, items, start, at);
            if v["fullscreen"].as_bool() == Some(true) {
                cx.set_fullscreen(m.id, true);
            }
        }
        "control" => {
            let v: Value = serde_json::from_str(rest).unwrap_or(Value::Null);
            control(m, cx, v["command"].as_str().unwrap_or(""), &v["value"]);
        }
        "debug" => m.debug(cx, rest),
        _ => {}
    }
}

/// `videos_control`'s commands.
pub fn control(m: &mut Videos, cx: &mut Cx<Videos>, command: &str, value: &Value) {
    let num = value.as_f64().or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()));
    if !m.player.active() && command != "stop" {
        return;
    }
    match command {
        "play" => m.player.play(),
        "pause" => m.player.pause(&m.db),
        "toggle" => m.player.toggle(&m.db),
        "stop" => {
            if m.player.active() {
                m.close_player(cx);
            }
            return;
        }
        "next" => {
            if m.player.next(&m.db) {
                m.relayout(cx);
            }
        }
        "previous" => m.player.prev(&m.db),
        "seek" => m.player.seek(num.unwrap_or(0.0)),
        "forward" => m.player.skip(num.unwrap_or(10.0)),
        "back" => m.player.skip(-num.unwrap_or(10.0)),
        "volume" => {
            m.player.set_volume((num.unwrap_or(80.0) / 100.0) as f32);
            m.player.set_muted(false);
            m.save_state();
        }
        "mute" => m.player.set_muted(true),
        "unmute" => m.player.set_muted(false),
        "fullscreen" => {
            if m.player.mini {
                m.expand(cx);
            }
            cx.set_fullscreen(m.id, true);
        }
        "exit_fullscreen" => cx.set_fullscreen(m.id, false),
        "speed" => m.player.set_speed(num.unwrap_or(1.0) as f32),
        "subtitles" => {
            let want = value.as_str().unwrap_or("off").to_lowercase();
            let i = if want == "off" { None } else { m.player.tracks.iter().position(|tr| tr.lang.to_lowercase().starts_with(&want) || tr.label.to_lowercase().contains(&want)) };
            m.player.set_subs(i);
        }
        _ => return,
    }
    m.player.mark_overlay_all();
    m.place_video(cx);
    cx.mark(m.id);
    m.write_state();
}

impl Videos {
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
            if self.player.hold.is_some() {
                let was = self.player.mini_area();
                if self.player.mini_drag(x, y) {
                    self.player.layout_mini(self.w, self.h);
                    cx.mark_area(self.id, was);
                    cx.mark_area(self.id, self.player.mini_area());
                    self.place_video(cx);
                }
                return;
            }
            if self.player.seek_drag.is_some() {
                return self.seek_to(cx, x, false);
            }
            if self.player.vol_drag {
                return self.volume_to(cx, x);
            }
            if self.playing_page() {
                let was = self.player.controls_shown();
                self.player.show_controls();
                if !was {
                    self.player.mark_overlay_all();
                    self.place_video(cx);
                    cx.mark(self.id);
                }
            }
        }
        let free = self.menu.is_none() && self.dialog.is_none() && !self.top.bar.menu_open();
        if self.tags.is_open() || free && !self.playing_page() {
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
                if self.player.hold.is_some() {
                    if self.player.mini_release(self.w, self.h) {
                        self.expand(cx);
                    } else {
                        self.relayout(cx);
                        self.save_state();
                    }
                    return;
                }
                if let Some((b, chip)) = self.strip_press.take() {
                    let dragged = self.strip(b).is_some_and(|s| s.release());
                    if let (false, Some(i), VIEWS) = (dragged, chip, b) {
                        if let Some((v, ..)) = LIB_VIEWS.get(i as usize) {
                            self.set_lib_view(cx, *v);
                        }
                    } else if let (false, Some(i)) = (dragged, chip) {
                        self.chip(cx, b as usize, i as usize, x, y);
                    }
                }
                if self.player.seek_drag.is_some() {
                    self.seek_to(cx, x, true);
                }
                if self.player.vol_drag {
                    self.player.vol_drag = false;
                    self.save_state();
                }
            }
            Pointer::Press { button: button @ (BTN_LEFT | BTN_RIGHT), x, y } => {
                if self.top.bar.menu_open() {
                    let pages = view::pages(self);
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
                if self.player.menu.is_some() {
                    self.player.menu_click(&self.text, x, y);
                    self.player.mark_overlay_all();
                    self.place_video(cx);
                    self.save_state();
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
                let top = if self.playing_page() { crate::player::HEADER } else { lite_ui::top::H };
                match self.hit_at(x, y) {
                    Some(h) => self.press(cx, h, x, y, button),
                    None if y < top && self.dialog.is_none() && !cx.is_fullscreen(self.id) => {
                        self.blur_search(cx);
                        cx.begin_move(id);
                    }
                    None => self.blur_search(cx),
                }
            }
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if self.menu.is_some() || self.dialog.is_some() {
                    return;
                }
                if self.playing_page() && self.player.menu.is_some() {
                    // The wheel is the menu's while one is open, also beside it.
                    if self.player.menu_wheel(x, y, dy) {
                        self.player.mark_overlay_all();
                        self.place_video(cx);
                    }
                    return;
                }
                if self.playing_page() {
                    // The wheel over the picture sets the volume.
                    self.player.set_volume(self.player.volume - dy.signum() * 0.05);
                    self.player.show_controls();
                    self.player.mark_overlay_all();
                    self.place_video(cx);
                    cx.mark_area(self.id, self.player.lay.bar);
                    return;
                }
                let strip = self.hits.iter().rev().find_map(|(r, h)| match h {
                    Hit::Strip(b) if inside(*r, x, y) => Some(*b as usize),
                    _ => None,
                });
                if let Some(b) = strip.filter(|b| self.strips.get_mut(*b).is_some_and(|s| s.wheel(dy))) {
                    cx.mark_area(self.id, view::strip_view(self, b));
                } else if self.lay.rail.2 > 0.0 && self.side.wheel(x, y, dy) {
                    self.side.mark(cx, self.id);
                } else if view::views_line(self) && inside(view::views_view(self), x, y) && self.views.wheel(dy) {
                    cx.mark_area(self.id, view::views_view(self));
                } else if inside(self.lay.body, x, y) && self.scroll.by(dy) {
                    self.mark_scrolled(cx);
                }
            }
            _ => {}
        }
    }

    fn motion(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        if self.player.menu.is_some() {
            if self.player.menu_hover(&self.text, x, y) {
                self.player.mark_overlay_all();
                self.place_video(cx);
            }
            return;
        }
        if let Some((m, _)) = &mut self.menu {
            if m.pointer(&self.text, x, y) {
                let r = m.area();
                cx.mark_area(self.id, inflate(r, 16.0));
            }
            return;
        }
        let h = self.hit_at(x, y).filter(|h| !matches!(h, Hit::Modal | Hit::P(PHit::Stage | PHit::Mini)));
        let h = if self.dialog.is_some() { h.filter(|h| matches!(h, Hit::Dlg(_))) } else { h };
        let changed = self.fx.hover(h);
        let overlay = changed.iter().any(|c| matches!(c, Hit::P(_)));
        for c in changed {
            self.mark_hit(cx, c);
        }
        if overlay && self.player.lay.full {
            self.place_video(cx);
        }
    }

    /// The progress bar under the pointer: the position shown while
    /// dragging, the seek on release.
    fn seek_to(&mut self, cx: &mut Cx<Self>, x: f32, done: bool) {
        let s = self.player.lay.progress;
        let f = ((x - s.0) / s.2.max(1.0)).clamp(0.0, 1.0);
        if done {
            self.player.seek_drag = None;
            let d = self.player.duration();
            if d > 0.0 {
                self.player.seek(f as f64 * d);
            }
        } else {
            self.player.seek_drag = Some(f);
        }
        let margin = self.margin(cx);
        for r in self.player.progress_areas() {
            if self.player.lay.full {
                self.player.mark_overlay(r, margin);
            } else {
                cx.mark_area(self.id, r);
            }
        }
        self.place_video(cx);
    }

    fn volume_to(&mut self, cx: &mut Cx<Self>, x: f32) {
        let v = self.player.lay.volume;
        if v.2 <= 0.0 {
            return;
        }
        let f = ((x - v.0 - 8.0) / (v.2 - 16.0).max(1.0)).clamp(0.0, 1.0);
        self.player.set_volume(f);
        self.player.set_muted(false);
        let margin = self.margin(cx);
        if self.player.lay.full {
            self.player.mark_overlay(inflate(v, 4.0), margin);
            self.place_video(cx);
        } else {
            cx.mark_area(self.id, inflate(v, 4.0));
            cx.mark_area(self.id, self.player.lay.bar);
        }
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
            if let Hit::Card(b, i) | Hit::CardPlay(b, i) = h {
                self.card_menu(cx, b, i, (x, y, 1.0, 1.0));
            }
            return;
        }
        match h {
            Hit::Section(i) => {
                if let Some((s, _, _)) = SECTIONS.get(i as usize) {
                    self.set_section(cx, *s);
                }
            }
            Hit::LibView(i) if view::views_line(self) => {
                self.views.press(x);
                self.strip_press = Some((VIEWS, Some(i as u16)));
            }
            Hit::ViewStrip => {
                self.views.press(x);
                self.strip_press = Some((VIEWS, None));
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
                let pages = view::pages(self);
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
            Hit::CardPlay(b, i) => self.play_cards(cx, b as usize, i as usize),
            Hit::ShelfPrev(b) | Hit::ShelfNext(b) => {
                let cols = view::cols(self, self.blocks.get(b as usize).map_or(lite_ui::media::Shape::Wide, Block::shape)).0;
                if let Some(Block::Shelf { first, cards, .. }) = self.blocks.get_mut(b as usize) {
                    *first = if matches!(h, Hit::ShelfPrev(_)) { first.saturating_sub(cols) } else { (*first + cols).min(cards.len().saturating_sub(1)) };
                    cx.mark_area(self.id, view::block_rect(self, b as usize));
                }
            }
            Hit::HeroAct(b, i) => {
                let start = self.hero;
                if i == 0 {
                    self.play_cards(cx, b as usize, start);
                } else if let Some(c) = model::block_cards(self, b as usize).and_then(|c| c.get(start)).cloned() {
                    if i == 1 { self.later_card(&c) } else { self.about(cx, &c) }
                }
            }
            Hit::HeroDot(b, i) => {
                self.hero = i as usize;
                let _ = b;
                self.relayout(cx);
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
                        self.act(cx, a);
                    }
                }
            }
            Hit::LoadMore => {
                model::load_more(self);
                self.relayout(cx);
            }
            Hit::P(PHit::Mini) => self.player.mini_press(x, y),
            Hit::P(ph) => self.player_control(cx, ph, x),
            Hit::Dlg(d) => self.dialog_press(cx, d),
            Hit::Modal => {}
        }
        let _ = y;
    }

    fn player_control(&mut self, cx: &mut Cx<Self>, ph: PHit, x: f32) {
        self.player.show_controls();
        match ph {
            PHit::Close => return self.minimize(cx),
            PHit::MiniClose => return self.close_player(cx),
            PHit::Mini => return self.expand(cx),
            PHit::Play => self.player.toggle(&self.db),
            PHit::Back10 => self.player.skip(-crate::player::SKIP_S),
            PHit::Fwd10 => self.player.skip(crate::player::SKIP_S),
            PHit::Prev => {
                self.player.prev(&self.db);
                self.relayout(cx);
            }
            PHit::Next => {
                if self.player.next(&self.db) {
                    self.relayout(cx);
                }
            }
            PHit::Seek => {
                if self.player.duration() > 0.0 {
                    return self.seek_to(cx, x, false);
                }
            }
            PHit::Mute => {
                let on = !self.player.muted;
                self.player.set_muted(on);
            }
            PHit::Volume => {
                self.player.vol_drag = true;
                return self.volume_to(cx, x);
            }
            PHit::Subs => {
                if !self.player.tracks.is_empty() {
                    self.player.open_menu(&self.text, PHit::Subs);
                }
            }
            PHit::Speed => self.player.open_menu(&self.text, PHit::Speed),
            PHit::Full => return self.toggle_full(cx),
            PHit::Stage => {
                if self.player.lay.full && !self.player.controls_shown() {
                    // The first click brings the controls back.
                } else {
                    self.player.toggle(&self.db);
                }
            }
        }
        self.player.mark_overlay_all();
        self.place_video(cx);
        cx.mark_area(self.id, self.player.lay.bar);
        cx.mark_area(self.id, self.player.lay.header);
        self.write_state();
    }

    // ---------- pages ----------

    fn chip(&mut self, cx: &mut Cx<Self>, b: usize, i: usize, x: f32, y: f32) {
        let Some(Block::Chips(chips)) = self.blocks.get(b) else { return };
        let Some(c) = chips.get(i).cloned() else { return };
        let anchor = self.hits.iter().find(|(_, h)| *h == Hit::Chip(b as u16, i as u16)).map(|(r, _)| *r).unwrap_or((x, y, 1.0, 1.0));
        self.chip_act(cx, c.act, anchor);
    }

    fn chip_act(&mut self, cx: &mut Cx<Self>, act: ChipAct, anchor: R) {
        match act {
            ChipAct::Source => {
                let cur = model::source(self);
                let e = model::SOURCES.iter().enumerate().map(|(k, s)| Entry::Item(MItem::new(SOURCE_ID + k as u32, s.name(), model::source_icon(s.key())).checked(*s == cur))).collect();
                self.menu = Some((ContextMenu::open(&self.text, e, anchor, (self.w, self.h)), MenuFor::Source));
                cx.mark(self.id);
            }
        }
    }

    /// What the tags control says: opens its menu, applies or clears a tag.
    fn tags_did(&mut self, cx: &mut Cx<Self>, took: Took) -> bool {
        if let Some(r) = took.mark {
            cx.mark_area(self.id, r);
        }
        match took.event {
            Some(TagEvent::Open) => {
                self.blur_search(cx);
                let groups = model::tag_groups(&self.yt_chips);
                let at = self.top.rect_of(Hit::Act(Act::Tags)).or_else(|| self.top.bar.hits().find(|(_, k)| k.is_none()).map(|(r, _)| r)).unwrap_or((self.w - 60.0, 10.0, 34.0, 34.0));
                self.tags.open(&self.text, (self.w, self.h), Some(at), groups, &self.query);
                cx.mark(self.id);
            }
            Some(TagEvent::Apply(t)) => self.apply_tag(cx, &t),
            Some(TagEvent::Clear(t)) => {
                if t.id.starts_with("topic:") {
                    self.back(cx);
                } else if t.text().is_some() {
                    self.search.set("");
                    self.run_search(cx);
                } else {
                    self.saved.discover.view = model::source(self).views()[0].into();
                    self.set_section(cx, Section::Discover);
                }
            }
            Some(TagEvent::Changed) => self.relayout(cx),
            Some(TagEvent::Extra(..)) | None => {}
        }
        took.used
    }

    pub fn apply_tag(&mut self, cx: &mut Cx<Self>, t: &Tag) {
        if let Some(q) = t.text() {
            self.search.set(q);
            self.run_search(cx);
            self.relayout(cx);
        } else if let Some(name) = t.id.strip_prefix("topic:") {
            self.trail.retain(|d| !matches!(d, Detail::Topic(_)));
            self.open_detail(cx, Detail::Topic(name.into()));
        } else if let Some((src, view)) = t.id.strip_prefix("view:").and_then(|v| v.split_once('/')) {
            self.saved.discover = crate::DiscoverState { source: src.into(), view: view.into() };
            self.set_section(cx, Section::Discover);
        }
    }

    /// Plays block `b`'s videos from card `i`.
    fn play_cards(&mut self, cx: &mut Cx<Self>, b: usize, i: usize) {
        let Some(cards) = model::block_cards(self, b) else { return };
        let cards: Vec<model::Card> = cards.to_vec();
        let Some(c) = cards.get(i) else { return };
        match &c.data {
            Payload::Item(_) => {
                let items: Vec<Item> = cards.iter().filter_map(|c| c.item().cloned()).collect();
                let at = cards[..i].iter().filter(|c| c.item().is_some()).count();
                self.play_items(cx, items, at, None);
            }
            Payload::Yt(_) => {
                let list: Vec<_> = cards[i..].iter().filter_map(|c| if let Payload::Yt(v) = &c.data { Some((**v).clone()) } else { None }).take(30).collect();
                let rows = model::youtube_rows(self, &list);
                self.play_items(cx, rows, 0, None);
            }
            Payload::Disc(d) => {
                let list: Vec<_> = cards[i..].iter().filter_map(|c| if let Payload::Disc(v) = &c.data { Some((**v).clone()) } else { None }).take(30).collect();
                match model::discover_rows(self, &list) {
                    Some(rows) if !rows.is_empty() => self.play_items(cx, rows, 0, None),
                    _ => {
                        let id = d.id.clone();
                        if let Some(n) = &mut self.net {
                            n.send(Job::Resolve(vec![id], Then::Play));
                        }
                    }
                }
            }
            Payload::Show(name) => {
                let eps = library::list(&self.db, USER, &library::Filter { show: Some(name.clone()), limit: Some(5000), ..Default::default() }).unwrap_or_default();
                let at = library::next_episode(&eps).and_then(|n| eps.iter().position(|e| e.id == n.id)).unwrap_or(0);
                self.play_items(cx, eps, at, None);
            }
            Payload::List { id, .. } => {
                let items = store::items(&self.db, USER, id).unwrap_or_default();
                self.play_items(cx, items, 0, None);
            }
            Payload::NewList => {}
        }
    }

    fn card(&mut self, cx: &mut Cx<Self>, b: usize, i: usize) {
        let Some(c) = model::block_cards(self, b).and_then(|c| c.get(i)).cloned() else { return };
        match &c.data {
            Payload::Show(name) => self.open_detail(cx, Detail::Show(name.clone())),
            Payload::List { id, name, .. } => self.open_detail(cx, Detail::List { id: id.clone(), name: name.clone() }),
            Payload::NewList => self.prompt_new_list(cx, Vec::new()),
            _ => self.play_cards(cx, b, i),
        }
    }

    /// Opens what there is to know of a card's video: its show, else its own page.
    fn about(&mut self, cx: &mut Cx<Self>, c: &model::Card) {
        match (c.item(), self.card_ids(c)) {
            (Some(it), _) if !it.show.is_empty() => self.open_detail(cx, Detail::Show(it.show.clone())),
            (_, Some(ids)) if !ids.is_empty() => self.open_detail(cx, Detail::Video(ids[0].clone())),
            _ => {
                if let Payload::Disc(d) = &c.data {
                    crate::open_link(&d.page_url);
                }
            }
        }
    }

    /// The line of chips `b`: a block's, or the library's views.
    fn strip(&mut self, b: u16) -> Option<&mut lite_ui::chipstrip::ChipStrip> {
        if b == VIEWS { Some(&mut self.views) } else { self.strips.get_mut(b as usize) }
    }

    fn strip_area(&self, b: u16) -> R {
        if b == VIEWS { view::views_view(self) } else { view::strip_view(self, b as usize) }
    }

    /// The ids of a card's videos as rows (YouTube and Discover hits are
    /// stored); `None` when a Discover video has to be asked for first.
    fn card_ids(&mut self, c: &model::Card) -> Option<Vec<String>> {
        match &c.data {
            Payload::Item(it) => Some(vec![it.id.clone()]),
            Payload::Yt(v) => Some(model::youtube_rows(self, std::slice::from_ref(v)).into_iter().map(|i| i.id).collect()),
            Payload::Disc(d) => model::discover_rows(self, std::slice::from_ref(d)).map(|r| r.into_iter().map(|i| i.id).collect()),
            _ => Some(Vec::new()),
        }
    }

    fn later_card(&mut self, c: &model::Card) {
        match self.card_ids(c) {
            Some(ids) if !ids.is_empty() => add_to_later(self, &ids),
            Some(_) => {}
            None => {
                if let (Payload::Disc(d), Some(n)) = (&c.data, &mut self.net) {
                    n.send(Job::Resolve(vec![d.id.clone()], Then::Later));
                }
            }
        }
    }

    fn list_entries(&self) -> Vec<Entry> {
        let mut v = vec![Entry::Item(MItem::new(LIST_ID, t("plugin.videos.lists.new"), "ui/plus")), Entry::Separator];
        if let Some(a) = store::lists(&self.db, USER).ok().and_then(|v| v.as_array().cloned()) {
            for (k, l) in a.iter().enumerate().take(40) {
                let name = if l["kind"] == "later" { t("plugin.videos.lists.later").to_string() } else { l["name"].as_str().unwrap_or("").to_string() };
                v.push(Entry::Item(MItem::new(LIST_ID + 1 + k as u32, name, "ui/list-ordered")));
            }
        }
        v
    }

    pub fn card_menu(&mut self, cx: &mut Cx<Self>, b: u16, i: u32, anchor: R) {
        let Some(c) = model::block_cards(self, b as usize).and_then(|c| c.get(i as usize)).cloned() else { return };
        let in_list = matches!(self.trail.last(), Some(Detail::List { .. }));
        let in_show = matches!(self.trail.last(), Some(Detail::Show(_)));
        let mut e = vec![Entry::Heading(c.title.clone())];
        let add = Entry::Submenu(MItem::new(act_id(Act::AddToList), Act::AddToList.label(), Act::AddToList.icon()), self.list_entries());
        match &c.data {
            Payload::Item(it) => {
                e.push(item(Act::Play));
                if it.resume_ms() > 0 {
                    e.push(item(Act::PlayFromStart));
                }
                e.push(item(Act::Later));
                e.push(add);
                e.push(Entry::Separator);
                e.push(item(if it.watched { Act::Unwatched } else { Act::Watched }));
                e.push(item(if it.favorite { Act::Unfavorite } else { Act::Favorite }));
                if !it.show.is_empty() && !in_show {
                    e.push(item(Act::OpenShow));
                }
                if in_list {
                    e.push(item(Act::RemoveFromList));
                }
                if !it.page_url.is_empty() {
                    e.push(item(Act::SourcePage));
                }
            }
            Payload::Yt(_) | Payload::Disc(_) => {
                e.extend([item(Act::Play), item(Act::Later), add, Entry::Separator, item(Act::SourcePage)]);
            }
            Payload::Show(_) => e.push(item(Act::Play)),
            Payload::List { later, .. } => {
                e.push(item(Act::Play));
                if !later {
                    e.extend([Entry::Separator, item(Act::RenameList), item(Act::DeleteList)]);
                }
            }
            Payload::NewList => return,
        }
        self.menu = Some((ContextMenu::open(&self.text, e, anchor, (self.w, self.h)), MenuFor::Card(b, i)));
        cx.mark(self.id);
    }

    fn menu_command(&mut self, cx: &mut Cx<Self>, id: u32, w: MenuFor) {
        let (b, i) = match w {
            MenuFor::Source => {
                if let Some(s) = model::SOURCES.get(id.wrapping_sub(SOURCE_ID) as usize) {
                    self.saved.discover = crate::DiscoverState { source: s.key().into(), view: s.views()[0].into() };
                    self.save_state();
                    self.scroll.reset();
                    self.strips.clear();
                    self.reload(cx);
                }
                return;
            }
            MenuFor::Card(b, i) => (b, i),
        };
        let Some(c) = model::block_cards(self, b as usize).and_then(|c| c.get(i as usize)).cloned() else { return };
        if (LIST_ID..LIST_ID + 100).contains(&id) {
            let Some(ids) = self.card_ids(&c) else {
                if let (Payload::Disc(d), Some(n)) = (&c.data, &mut self.net) {
                    if id > LIST_ID {
                        let lists = store::lists(&self.db, USER).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
                        if let Some(l) = lists.get((id - LIST_ID - 1) as usize) {
                            n.send(Job::Resolve(vec![d.id.clone()], Then::AddTo(l["id"].as_str().unwrap_or("").into())));
                        }
                    }
                }
                return;
            };
            if id == LIST_ID {
                return self.prompt_new_list(cx, ids);
            }
            let lists = store::lists(&self.db, USER).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
            if let Some(l) = lists.get((id - LIST_ID - 1) as usize) {
                let lid = l["id"].as_str().unwrap_or("").to_string();
                add_to_list(self, &lid, &ids);
            }
            return;
        }
        let Some(a) = act_of(id) else { return };
        let ids = || c.item().map(|i| vec![i.id.clone()]).unwrap_or_default();
        match a {
            Act::Play => self.card(cx, b as usize, i as usize),
            Act::PlayFromStart => {
                if let Some(it) = c.item().cloned() {
                    self.play_items(cx, vec![it], 0, Some(0.0));
                }
            }
            Act::Later => self.later_card(&c),
            Act::Watched | Act::Unwatched => {
                let on = a == Act::Watched;
                if library::set_watched(&self.db, USER, &ids(), on).is_ok() {
                    self.toast(t(if on { "plugin.videos.toast.markedWatched" } else { "plugin.videos.toast.markedUnwatched" }), false);
                    crate::notify_widgets();
                    self.reload(cx);
                }
            }
            Act::Favorite | Act::Unfavorite => {
                let on = a == Act::Favorite;
                if library::set_favorite(&self.db, USER, &ids(), on).is_ok() {
                    self.toast(t(if on { "plugin.videos.toast.favorited" } else { "plugin.videos.toast.unfavorited" }), false);
                    self.reload(cx);
                }
            }
            Act::RemoveFromList => {
                if let (Some(Detail::List { id: lid, .. }), Some(it)) = (self.trail.last().cloned(), c.item()) {
                    if store::remove_video(&self.db, USER, &lid, &it.id).is_ok() {
                        self.reload(cx);
                    }
                }
            }
            Act::OpenShow => {
                if let Some(it) = c.item() {
                    let show = it.show.clone();
                    self.open_detail(cx, Detail::Show(show));
                }
            }
            Act::SourcePage => {
                let url = match &c.data {
                    Payload::Item(it) => it.page_url.clone(),
                    Payload::Disc(d) => d.page_url.clone(),
                    Payload::Yt(v) => lite_videos_core::discover::youtube::watch_url(&v.video_id),
                    _ => String::new(),
                };
                crate::open_link(&url);
            }
            Act::RenameList | Act::DeleteList => {
                if let Payload::List { id, name, .. } = &c.data {
                    self.list_act(cx, a, id.clone(), name.clone());
                }
            }
            _ => {}
        }
    }

    fn list_act(&mut self, cx: &mut Cx<Self>, a: Act, id: String, name: String) {
        if a == Act::RenameList {
            let mut p = Prompt::new(t("plugin.videos.lists.renamePrompt").into(), &name, t("plugin.videos.lists.rename"), t("plugin.videos.action.cancel"));
            p.layout(&self.text, self.w, self.h);
            self.dialog = Some(Dialog::Prompt(p, PromptFor::RenameList(id)));
        } else {
            let mut c = Confirm::new(i18n::tf("plugin.videos.lists.deleteConfirm", &[("name", &name)]), t("plugin.videos.lists.delete"), t("plugin.videos.action.cancel"), true);
            c.layout(&self.text, self.w, self.h);
            self.dialog = Some(Dialog::Confirm(c, ConfirmFor::DeleteList(id)));
        }
        self.fx.reset();
        cx.mark(self.id);
    }

    fn prompt_new_list(&mut self, cx: &mut Cx<Self>, ids: Vec<String>) {
        let mut p = Prompt::new(t("plugin.videos.lists.newPrompt").into(), "", t("plugin.videos.lists.create"), t("plugin.videos.action.cancel"));
        p.layout(&self.text, self.w, self.h);
        self.dialog = Some(Dialog::Prompt(p, PromptFor::NewList(ids)));
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn act(&mut self, cx: &mut Cx<Self>, a: Act) {
        match a {
            Act::Rescan => {
                self.start_scan(true);
                self.toast(t("plugin.videos.scan.started"), false);
                self.mark_scan(cx);
            }
            Act::Settings => self.open_settings(cx),
            Act::OpenFiles => {
                let mut fc = FileChooser::open(Options::open(true).start(self.home.clone()));
                fc.layout(&self.text, self.w, self.h);
                self.chooser = Some(fc);
                cx.mark(self.id);
            }
            Act::PlayAll => {
                let items = model::page_items(self);
                self.play_items(cx, items, 0, None);
            }
            Act::Play => {
                if let Some(Detail::Show(name)) = self.trail.last().cloned() {
                    let eps = library::list(&self.db, USER, &library::Filter { show: Some(name), limit: Some(5000), ..Default::default() }).unwrap_or_default();
                    let at = library::next_episode(&eps).and_then(|n| eps.iter().position(|e| e.id == n.id)).unwrap_or(0);
                    self.play_items(cx, eps, at, None);
                } else {
                    self.video_act(cx, a);
                }
            }
            Act::NewList => self.prompt_new_list(cx, Vec::new()),
            Act::Tags => {
                self.tags_did(cx, Took { used: true, event: Some(TagEvent::Open), mark: None });
            }
            Act::Later | Act::Favorite | Act::Unfavorite | Act::Watched | Act::Unwatched | Act::PlayFromStart | Act::SourcePage => self.video_act(cx, a),
            Act::RenameList | Act::DeleteList => {
                if let Some(Detail::List { id, name }) = self.trail.last().cloned() {
                    self.list_act(cx, a, id, name);
                }
            }
            _ => {}
        }
    }

    /// An action of a video's own page.
    fn video_act(&mut self, cx: &mut Cx<Self>, a: Act) {
        let Some(Detail::Video(id)) = self.trail.last().cloned() else { return };
        let Ok(Some(it)) = library::item(&self.db, USER, &id) else { return };
        let ids = [id];
        match a {
            Act::Play => self.play_items(cx, vec![it], 0, None),
            Act::PlayFromStart => self.play_items(cx, vec![it], 0, Some(0.0)),
            Act::Later => add_to_later(self, &ids),
            Act::SourcePage => crate::open_link(&it.page_url),
            Act::Favorite | Act::Unfavorite => {
                if library::set_favorite(&self.db, USER, &ids, a == Act::Favorite).is_ok() {
                    self.reload(cx);
                }
            }
            Act::Watched | Act::Unwatched => {
                if library::set_watched(&self.db, USER, &ids, a == Act::Watched).is_ok() {
                    crate::notify_widgets();
                    self.reload(cx);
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
            Some(Dialog::Settings(s)) => view::place_settings((w, h), s),
            None => {}
        }
    }

    pub fn open_settings(&mut self, cx: &mut Cx<Self>) {
        let v = library::folders_json(&self.db, USER, &self.home);
        let folders = v["folders"].as_array().map(|a| a.iter().map(|f| FolderRow { path: f["path"].as_str().unwrap_or("").into(), display: f["display"].as_str().unwrap_or("").into(), missing: f["exists"] == false }).collect()).unwrap_or_default();
        let mut s = Settings { modal: Modal::place((self.w, self.h), true, 100.0), folders, tool: tool_state() };
        view::place_settings((self.w, self.h), &mut s);
        self.dialog = Some(Dialog::Settings(Box::new(s)));
        self.fx.reset();
        cx.mark(self.id);
    }

    fn save_folders(&mut self, cx: &mut Cx<Self>, list: Vec<String>) {
        match library::set_folders(&self.db, USER, &self.home, &list) {
            Ok(_) => {
                self.start_scan(false);
                let tool = match &self.dialog {
                    Some(Dialog::Settings(s)) => Some(s.tool.clone()),
                    _ => None,
                };
                self.open_settings(cx);
                if let (Some(tool), Some(Dialog::Settings(s))) = (tool, &mut self.dialog) {
                    s.tool = tool;
                }
            }
            Err(e) => self.toast(e.to_string(), true),
        }
    }

    fn dialog_press(&mut self, cx: &mut Cx<Self>, d: DHit) {
        match d {
            DHit::Cancel | DHit::Close => {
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
            DHit::Reset => self.save_folders(cx, Vec::new()),
            DHit::AddFolder => {
                let mut fc = FileChooser::open(Options::folder().title(t("plugin.videos.settings.add")).start(self.home.clone()));
                fc.layout(&self.text, self.w, self.h);
                self.chooser = Some(fc);
                cx.mark(self.id);
            }
            DHit::Tool => {
                let Some(Dialog::Settings(s)) = &mut self.dialog else { return };
                let job = match &s.tool {
                    ToolState::Missing => Job::YtInstall,
                    ToolState::Found { own: true, .. } => Job::YtUpdate,
                    _ => return,
                };
                s.tool = ToolState::Working;
                if let Some(n) = &mut self.net {
                    n.send(job);
                }
                cx.mark(self.id);
            }
        }
    }

    fn confirmed(&mut self, cx: &mut Cx<Self>, what: ConfirmFor) {
        match what {
            ConfirmFor::DeleteList(id) => {
                if store::delete(&self.db, USER, &id).is_ok() {
                    if matches!(self.trail.last(), Some(Detail::List { id: d, .. }) if *d == id) {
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
            PromptFor::NewList(ids) => match store::create(&self.db, USER, &name) {
                Ok(id) => {
                    if !ids.is_empty() {
                        let _ = store::add(&self.db, USER, &id, &ids);
                        self.toast(i18n::tf("plugin.videos.toast.addedTo", &[("name", &name)]), false);
                    }
                    if self.saved.section == Section::Library {
                        self.reload(cx);
                    }
                }
                Err(e) => self.toast(e.to_string(), true),
            },
            PromptFor::RenameList(id) => {
                if store::rename(&self.db, USER, &id, &name).is_ok() {
                    if let Some(Detail::List { id: d, name: n }) = self.trail.last_mut() {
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
                if let Some(Dialog::Settings(s)) = &self.dialog {
                    if let Some(dir) = paths.first() {
                        let mut list: Vec<String> = s.folders.iter().map(|f| f.path.clone()).collect();
                        list.push(dir.to_string_lossy().into_owned());
                        self.save_folders(cx, list);
                    }
                } else if let Some(n) = &mut self.net {
                    n.send(Job::Open(paths.iter().map(|p| p.to_string_lossy().into_owned()).collect()));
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
        if self.player.menu.is_some() {
            if k.code == code::ESC {
                self.player.menu = None;
                self.player.mark_overlay_all();
                self.place_video(cx);
            }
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
                Dialog::Settings(s) => {
                    if k.code == code::ESC {
                        cx.mark(self.id);
                    } else {
                        self.dialog = Some(Dialog::Settings(s));
                    }
                }
            }
            return;
        }
        if self.playing_page() {
            return self.player_key(cx, k);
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
            code::ESC | code::BACKSPACE => {
                self.back(cx);
            }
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
                } else if ctrl && k.letter == Some('o') {
                    self.act(cx, Act::OpenFiles);
                } else if self.player.mini && k.ch == Some(' ') {
                    self.player_control(cx, PHit::Play, 0.0);
                } else if ctrl && k.letter == Some('q') {
                    self.player.stop(&self.db);
                    cx.quit();
                }
            }
        }
    }

    /// The player's keys (LiteAura's): space or k plays and pauses, the
    /// arrows or j and l skip ten seconds, up and down the volume, f full
    /// screen, m mute, c the subtitles, Shift+N and Shift+P the next and
    /// previous video, Esc leaves full screen then the player.
    pub fn player_key(&mut self, cx: &mut Cx<Self>, k: Key) {
        let letter = k.letter.or(k.ch).map(|c| c.to_ascii_lowercase());
        let p = &mut self.player;
        match (k.code, letter) {
            (code::ESC, _) | (code::BACKSPACE, _) => {
                self.back(cx);
                return;
            }
            (code::LEFT, _) | (_, Some('j')) => p.skip(-crate::player::SKIP_S),
            (code::RIGHT, _) | (_, Some('l')) => p.skip(crate::player::SKIP_S),
            (code::UP, _) => p.set_volume(p.volume + 0.05),
            (code::DOWN, _) => p.set_volume(p.volume - 0.05),
            (_, Some(' ')) | (_, Some('k')) => p.toggle(&self.db),
            (_, Some('f')) if !k.ctrl => return self.toggle_full(cx),
            (_, Some('m')) => {
                let on = !p.muted;
                p.set_muted(on);
            }
            (_, Some('c')) => p.cycle_subs(),
            (_, Some('n')) if k.shift => {
                if p.next(&self.db) {
                    self.relayout(cx);
                }
            }
            (_, Some('p')) if k.shift => {
                p.prev(&self.db);
                self.relayout(cx);
            }
            (_, Some('q')) if k.ctrl => {
                p.stop(&self.db);
                cx.quit();
                return;
            }
            _ => return,
        }
        self.player.show_controls();
        self.player.mark_overlay_all();
        self.place_video(cx);
        cx.mark_area(self.id, self.player.lay.bar);
        self.save_state();
        self.write_state();
    }

    // ---------- debug (tests) ----------

    /// `debug section <home|library|discover|lists>`, `debug lib <view>`,
    /// `debug show <name>`, `debug search <q>`, `debug settings`,
    /// `debug menu <block> <card>`, `debug scroll <dy>`, `debug hero <i>`,
    /// `debug click <x> <y>`, `debug rclick <x> <y>`, `debug key <name>`,
    /// `debug discover <source> [view]`, `debug hits`.
    pub fn debug(&mut self, cx: &mut Cx<Self>, d: &str) {
        let (verb, arg) = d.split_once(' ').unwrap_or((d, ""));
        match verb {
            "hits" => {
                for (r, h) in &self.hits {
                    eprintln!("lite-videos hit {h:?} {} {} {} {}", r.0, r.1, r.2, r.3);
                }
            }
            "section" => {
                if arg == "lists" {
                    self.set_lib_view(cx, crate::LibView::Lists);
                } else if let Some((s, _, _)) = SECTIONS.iter().find(|s| s.2.ends_with(arg)) {
                    self.set_section(cx, *s);
                }
            }
            "lib" => {
                if let Some((v, _, _)) = LIB_VIEWS.iter().find(|v| v.2.ends_with(arg)) {
                    self.set_lib_view(cx, *v);
                }
            }
            "show" => self.open_detail(cx, Detail::Show(arg.into())),
            "search" => {
                self.search.set(arg);
                self.run_search(cx);
            }
            "settings" => self.open_settings(cx),
            "tags" => {
                self.tags_did(cx, Took { used: true, event: Some(TagEvent::Open), mark: None });
            }
            "discover" => {
                let mut it = arg.split_whitespace();
                let src = Source::parse(it.next().unwrap_or("archive")).unwrap_or(Source::Archive);
                let view = it.next().unwrap_or(src.views()[0]).to_string();
                self.saved.discover = crate::DiscoverState { source: src.key().into(), view };
                self.set_section(cx, Section::Discover);
            }
            "menu" => {
                let mut it = arg.split_whitespace().filter_map(|s| s.parse::<u32>().ok());
                let (b, i) = (it.next().unwrap_or(0), it.next().unwrap_or(0));
                let r = (self.w / 2.0, self.h / 3.0, 1.0, 1.0);
                self.card_menu(cx, b as u16, i, r);
            }
            "scroll" => {
                if self.scroll.by(arg.parse().unwrap_or(400.0)) {
                    self.mark_scrolled(cx);
                }
            }
            "hero" => {
                self.hero = arg.parse().unwrap_or(0);
                self.relayout(cx);
            }
            "key" => {
                let (code, ch) = match arg {
                    "space" => (0, Some(' ')),
                    "esc" => (code::ESC, None),
                    "left" => (code::LEFT, None),
                    "right" => (code::RIGHT, None),
                    "up" => (code::UP, None),
                    "down" => (code::DOWN, None),
                    s => (0, s.chars().next()),
                };
                self.on_key(cx, Key { code, ch, letter: ch, ctrl: false, shift: false, alt: false });
            }
            "click" | "rclick" => {
                let mut it = arg.split_whitespace().filter_map(|s| s.parse::<f32>().ok());
                let (x, y) = (it.next().unwrap_or(0.0), it.next().unwrap_or(0.0));
                let button = if verb == "rclick" { BTN_RIGHT } else { BTN_LEFT };
                let id = self.id;
                self.on_pointer(cx, id, Pointer::Motion { x, y });
                self.on_pointer(cx, id, Pointer::Press { button, x, y });
                self.on_pointer(cx, id, Pointer::Release { button, x, y });
            }
            _ => {}
        }
    }
}
