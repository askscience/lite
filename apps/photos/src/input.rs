//! What the window does with the pointer and the keys: the bars, the rail,
//! the grid (click opens, Ctrl or Shift click and a long press select, a
//! right click opens the photo menu, Ctrl + wheel changes between years,
//! months and days), the dialogs and menus, and the `debug …` messages of
//! the screenshot tests.

use std::time::Instant;

use lite_ui::app::{Cx, Id, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::dialog::DialogEvent;
use lite_ui::field::FieldEvent;
use lite_ui::geom::{inflate, inside};
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::{keys::code, Key, R};
use lite_photos_core::library;

use crate::model::Level;
use lite_ui::pinned::{TagEvent, Took};
use crate::{indexer, t, view, Act, ConfirmFor, DHit, Dialog, Hit, Kind, MenuFor, Photos, PlaceInfo, Press, PromptFor, View, SEARCH_DELAY, SECTIONS, USER};

/// Every action, by its menu id (`act as u32`).
const ALL: [Act; 40] = [
    Act::ZoomOut,
    Act::ZoomIn,
    Act::Select,
    Act::Scan,
    Act::Import,
    Act::Settings,
    Act::Slideshow,
    Act::RenameAlbum,
    Act::DeleteAlbum,
    Act::NewAlbum,
    Act::EmptyTrash,
    Act::SelectAll,
    Act::Favorite,
    Act::Unfavorite,
    Act::AddToAlbum,
    Act::RemoveFromAlbum,
    Act::Export,
    Act::Trash,
    Act::Restore,
    Act::DeleteForever,
    Act::Done,
    Act::Open,
    Act::Download,
    Act::CopyTo,
    Act::Cover,
    Act::Background,
    Act::Info,
    Act::StopSlideshow,
    Act::RotateLeft,
    Act::RotateRight,
    Act::Edit,
    Act::Share,
    Act::More,
    Act::Play,
    Act::Undo,
    Act::Redo,
    Act::Revert,
    Act::SaveCopy,
    Act::FlipH,
    Act::FlipV,
];

pub fn act_of(id: u32) -> Option<Act> {
    ALL.iter().copied().find(|a| *a as u32 == id)
}

fn item(a: Act) -> Entry {
    let mut it = Item::new(a as u32, a.label(), a.icon());
    it.danger = a.danger();
    Entry::Item(it)
}

impl Photos {
    /// The topmost hit under (x, y): dialogs and menus first, then the rest.
    pub fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    // ---------- pointer ----------

    pub fn on_pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if let Some((fc, _)) = &mut self.chooser {
            let e = fc.pointer(&self.text, ev, cx.modifiers());
            return self.chooser_event(cx, e);
        }
        if let Pointer::Enter { x, y } | Pointer::Motion { x, y } = ev {
            self.pointer = (x, y);
        }
        if self.face_pointer(cx, &ev) {
            return;
        }
        if self.menu.is_none() && self.dialog.is_none() {
            if self.editor.is_some() && self.editor_pointer(cx, &ev) {
                return;
            }
            if self.editor.is_none() && self.viewer.is_some() && self.viewer_pointer(cx, &ev) {
                return;
            }
        }
        let free = self.menu.is_none() && self.dialog.is_none() && self.editor.is_none() && self.viewer.is_none() && matches!(self.press, Press::None) && !self.top.bar.menu_open();
        if self.tags.is_open() || free {
            let took = self.tags.pointer(&self.text, ev, Some(self.pointer), (self.w, self.h));
            if self.tags_did(cx, took) {
                return;
            }
        }
        if let (Pointer::Motion { x, .. }, Some(_)) = (ev, self.chip_press) {
            if self.chips.drag(x) {
                cx.mark_area(self.id, view::chips_view(self));
            }
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => self.motion(cx, x, y),
            Pointer::Leave => {
                for h in self.fx.hover(None) {
                    self.mark_hit(cx, h);
                }
            }
            Pointer::Release { button, .. } => self.release(cx, button),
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
                            if let Some(r) = self.close_menu() {
                                cx.mark_area(self.id, r);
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
                match self.hit_at(x, y) {
                    Some(h) => self.press(cx, h, x, y, button),
                    None if y < lite_ui::top::H && self.dialog.is_none() && self.viewer.is_none() && self.editor.is_none() => {
                        self.blur_search(cx);
                        cx.begin_move(id);
                    }
                    None => self.blur_search(cx),
                }
            }
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if self.menu.is_some() || self.dialog.is_some() || self.viewer.is_some() || self.editor.is_some() {
                    return;
                }
                if view::chips_line(self) && inside(view::chips_view(self), x, y) && self.chips.wheel(dy) {
                    cx.mark_area(self.id, view::chips_view(self));
                } else if inside(self.lay.body, x, y) {
                    if cx.modifiers().0 && self.view.is_grid() && self.view_level().is_some() {
                        // Ctrl + wheel: years, months, days.
                        let next = self.level.step(if dy < 0.0 { 1 } else { -1 });
                        self.set_level(cx, next);
                    } else if self.scroll.by(dy) {
                        self.mark_scrolled(cx);
                    }
                } else if self.side.wheel(x, y, dy) {
                    self.side.mark(cx, self.id);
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
        if let Press::Cell { x: px, y: py, .. } = self.press {
            if (x - px).abs() + (y - py).abs() > 8.0 {
                self.press = Press::None;
            }
        }
        // Cells and the stage take no hover (no repaint per pointer move).
        let h = self.hit_at(x, y).filter(|h| !matches!(h, Hit::Cell(_) | Hit::ChipStrip | Hit::Modal | Hit::VStage | Hit::ECanvas | Hit::EHandle(_)));
        let h = if self.dialog.is_some() { h.filter(|h| matches!(h, Hit::Dlg(_))) } else { h };
        for c in self.fx.hover(h) {
            self.mark_hit(cx, c);
        }
    }

    fn release(&mut self, cx: &mut Cx<Self>, button: u32) {
        if button != BTN_LEFT {
            return;
        }
        if let Some(chip) = self.chip_press.take() {
            if let (false, Some(i)) = (self.chips.release(), chip) {
                self.set_view(cx, View::section(SECTIONS[i as usize].0), false);
            }
            return;
        }
        if let Press::Cell { idx, long, .. } = std::mem::replace(&mut self.press, Press::None) {
            if long {
                return;
            }
            let (ctrl, shift) = cx.modifiers();
            if self.selecting || ctrl || shift {
                if !self.selecting {
                    self.selecting = true;
                }
                self.toggle_select(cx, idx, shift);
            } else {
                self.open_viewer(cx, idx, false);
            }
        }
    }

    fn blur_search(&mut self, cx: &mut Cx<Self>) {
        if self.search.focused {
            self.search.focused = false;
            self.relayout(cx);
        }
    }

    pub fn press(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32, y: f32, button: u32) {
        if !matches!(h, Hit::Search | Hit::SearchClear) {
            self.blur_search(cx);
        }
        if button == BTN_RIGHT {
            if let Hit::Cell(i) = h {
                self.cell_menu(cx, i as usize, x, y);
            }
            return;
        }
        if let Hit::Dlg(d) = h {
            return self.dialog_press(cx, d);
        }
        if self.editor.is_some() {
            return self.editor_hit(cx, h, x, y);
        }
        if self.viewer.is_some() {
            return self.viewer_hit(cx, h, x, y);
        }
        match h {
            Hit::Search => {
                if !self.search.focused {
                    self.search.focused = true;
                    self.relayout(cx);
                }
                let parts = lite_ui::field::search_parts(self.lay.search, !self.search.is_empty());
                self.search.click(&self.text, parts.field, x, 13.5);
                cx.mark_area(self.id, self.lay.search);
            }
            Hit::SearchClear => {
                self.search.set("");
                self.search_due = None;
                self.run_search(cx);
                self.relayout(cx);
            }
            Hit::Page(i) => self.set_view(cx, View::section(view::PAGES[i as usize]), false),
            Hit::ChipStrip => {
                self.chips.press(x);
                self.chip_press = Some(None);
            }
            Hit::Section(i) if view::chips_line(self) => {
                self.chips.press(x);
                self.chip_press = Some(Some(i));
            }
            Hit::Section(i) => {
                let kind = SECTIONS[i as usize].0;
                self.set_view(cx, View::section(kind), false);
            }
            Hit::Back => self.go_back(cx),
            Hit::Act(a) | Hit::HeadAct(a) => self.act(cx, a, x, y),
            Hit::Tags => {
                self.tags_did(cx, Took { used: true, mark: None, event: Some(TagEvent::Open) });
            }
            Hit::More => {
                let pages = view::pages();
                let fill = view::fill(self, &pages);
                if let Some(r) = self.top.toggle_menu(&self.text, &fill, (self.w, self.h)) {
                    cx.mark_area(self.id, inflate(r, 16.0));
                }
            }
            Hit::Group(g) => {
                let Some(g) = self.groups.get(g as usize).copied() else { return };
                let ids: Vec<i64> = self.rows[g.start..g.end].iter().map(|r| r.id).collect();
                let all = ids.iter().all(|id| self.sel.contains(id));
                self.selecting = true;
                for id in ids {
                    if all {
                        self.sel.remove(&id);
                    } else {
                        self.sel.insert(id);
                    }
                }
                self.relayout(cx);
            }
            Hit::Cell(i) => {
                self.press = Press::Cell { idx: i as usize, x, y, at: Instant::now(), long: false };
            }
            Hit::Album(i) => {
                if let Some(a) = self.albums.get(i as usize) {
                    let next = View { kind: Kind::Album(a.id), title: a.name.clone(), filter: Default::default(), prev: None };
                    self.set_view(cx, next, true);
                }
            }
            Hit::Place(i) => {
                if let Some(PlaceInfo { name, keys, .. }) = self.places.get(i as usize).cloned() {
                    let f = lite_photos_core::store::Filter { place_key: Some(keys), ..Default::default() };
                    let title = if name.is_empty() { t("plugin.photos.places.unnamed").to_string() } else { name };
                    self.set_view(cx, View { kind: Kind::Results, title, filter: f, prev: None }, true);
                }
            }
            Hit::EmptyAction if self.view.kind == Kind::Albums => self.act(cx, Act::NewAlbum, x, y),
            Hit::EmptyAction => self.ask_add_folder(cx),
            _ => {}
        }
    }

    /// A tool of a bar (or its More menu).
    pub fn act(&mut self, cx: &mut Cx<Self>, a: Act, x: f32, y: f32) {
        if self.face.is_some() && self.viewer.is_some() {
            return self.face_act(cx, a);
        }
        if self.editor.is_some() {
            return self.editor_act(cx, a);
        }
        if self.viewer.is_some() {
            return self.viewer_act(cx, a);
        }
        let sel = self.selected();
        match a {
            Act::ZoomOut => self.set_level(cx, self.level.step(-1)),
            Act::ZoomIn => self.set_level(cx, self.level.step(1)),
            Act::Select => {
                let on = !self.selecting;
                self.set_selecting(cx, on);
            }
            Act::Scan => self.scan_now(cx, false),
            Act::Import => self.ask_import(cx),
            Act::Settings => self.open_settings(cx),
            Act::Slideshow => self.open_viewer(cx, 0, true),
            Act::Open => {
                let at = self.rows.iter().position(|r| Some(r.id) == self.head_id).unwrap_or(0);
                self.open_viewer(cx, at, false);
            }
            Act::RenameAlbum => {
                if let Kind::Album(id) = self.view.kind {
                    self.ask_prompt(cx, PromptFor::RenameAlbum(id));
                }
            }
            Act::DeleteAlbum => {
                if let Kind::Album(id) = self.view.kind {
                    self.ask_confirm(cx, ConfirmFor::DeleteAlbum(id));
                }
            }
            Act::NewAlbum => self.ask_prompt(cx, PromptFor::NewAlbum(Vec::new())),
            Act::EmptyTrash => self.ask_confirm(cx, ConfirmFor::EmptyTrash),
            Act::SelectAll => {
                self.sel = self.rows.iter().map(|r| r.id).collect();
                self.relayout(cx);
            }
            Act::Favorite => self.set_favorite(cx, sel, true),
            Act::AddToAlbum => self.open_pick(cx, sel),
            Act::RemoveFromAlbum => self.remove_from_album(cx, sel),
            Act::Export => {
                let anchor = self.top.rect_of(Hit::Act(Act::Export)).unwrap_or((x, y, 1.0, 1.0));
                let entries = vec![item(Act::Download), item(Act::CopyTo)];
                let m = ContextMenu::open(&self.text, entries, anchor, (self.w, self.h));
                self.menu = Some((m, MenuFor::Export(sel)));
                cx.mark(self.id);
            }
            Act::Trash => self.trash(cx, sel),
            Act::Restore => self.restore(cx, sel),
            Act::DeleteForever => self.ask_confirm(cx, ConfirmFor::DeleteForever(sel)),
            Act::Done => self.set_selecting(cx, false),
            _ => {}
        }
    }

    /// The photo menu (LiteAura's `cellMenu`) for cell `idx`, or the
    /// selection when the cell is in it.
    pub fn cell_menu(&mut self, cx: &mut Cx<Self>, idx: usize, x: f32, y: f32) {
        let Some(r) = self.rows.get(idx) else { return };
        let ids = if self.sel.contains(&r.id) && !self.sel.is_empty() { self.selected() } else { vec![r.id] };
        let entries = if self.view.kind == Kind::Trash {
            vec![item(Act::Restore), item(Act::DeleteForever)]
        } else {
            let mut v = vec![item(Act::Open), item(if r.favorite { Act::Unfavorite } else { Act::Favorite }), item(Act::AddToAlbum)];
            if matches!(self.view.kind, Kind::Album(_)) {
                v.push(item(Act::RemoveFromAlbum));
                if ids.len() == 1 {
                    v.push(item(Act::Cover));
                }
            }
            v.push(item(Act::Download));
            v.push(item(Act::CopyTo));
            if ids.len() == 1 && self.background_file(ids[0]).is_some() {
                v.push(item(Act::Background));
            }
            v.push(Entry::Separator);
            v.push(item(Act::Trash));
            v
        };
        let m = ContextMenu::at(&self.text, entries, x, y, (self.w, self.h));
        self.menu = Some((m, MenuFor::Photos(idx, ids)));
        self.fx.reset();
        cx.mark(self.id);
    }

    /// The file of photo `id`, when it can be the desktop's background.
    pub fn background_file(&self, id: i64) -> Option<std::path::PathBuf> {
        let it = lite_photos_core::store::item(&self.db, USER, id).ok().flatten().filter(|i| !i.is_video())?;
        Some(std::path::PathBuf::from(it.file_path())).filter(|p| lite_core::wallpaper::can_be(p))
    }

    pub fn set_background(&mut self, cx: &mut Cx<Self>, id: i64) {
        if let Some(f) = self.background_file(id) {
            lite_core::wallpaper::choose(&f);
            self.info(t("settings.appearance.background.updated").to_string());
            cx.mark(self.id);
        }
    }

    fn menu_command(&mut self, cx: &mut Cx<Self>, id: u32, what: MenuFor) {
        match what {
            MenuFor::Viewer => self.viewer_menu(cx, id),
            MenuFor::Ratio => self.set_ratio(cx, id as usize),
            MenuFor::Folded(_) => {
                if let Some(a) = act_of(id) {
                    let (x, y) = self.pointer;
                    self.act(cx, a, x, y);
                }
            }
            MenuFor::Export(ids) => match act_of(id) {
                Some(Act::Download) => self.ask_download(cx, ids),
                Some(Act::CopyTo) => self.ask_copy_to(cx, ids),
                _ => {}
            },
            MenuFor::Photos(idx, ids) => match act_of(id) {
                Some(Act::Open) => self.open_viewer(cx, idx, false),
                Some(Act::Favorite) => self.set_favorite(cx, ids, true),
                Some(Act::Unfavorite) => self.set_favorite(cx, ids, false),
                Some(Act::AddToAlbum) => self.open_pick(cx, ids),
                Some(Act::RemoveFromAlbum) => self.remove_from_album(cx, ids),
                Some(Act::Cover) => {
                    if let Some(first) = ids.first() {
                        self.set_cover(cx, *first);
                    }
                }
                Some(Act::Download) => self.ask_download(cx, ids),
                Some(Act::CopyTo) => self.ask_copy_to(cx, ids),
                Some(Act::Background) => self.set_background(cx, ids[0]),
                Some(Act::Trash) => self.trash(cx, ids),
                Some(Act::Restore) => self.restore(cx, ids),
                Some(Act::DeleteForever) => self.ask_confirm(cx, ConfirmFor::DeleteForever(ids)),
                _ => {}
            },
        }
    }

    // ---------- dialogs ----------

    fn dialog_press(&mut self, cx: &mut Cx<Self>, d: DHit) {
        let Some(dialog) = self.dialog.take() else { return };
        cx.mark(self.id);
        self.fx.reset();
        match dialog {
            Dialog::Confirm(_, what) => {
                if d == DHit::Ok {
                    self.confirmed(cx, what);
                }
            }
            Dialog::Prompt(p, what) => {
                if d == DHit::Ok {
                    let v = p.value().to_string();
                    self.prompted(cx, what, v);
                }
            }
            Dialog::Pick(pk) => match d {
                DHit::Pick(i) => {
                    if let Some(a) = self.albums.get(i as usize).map(|a| a.id) {
                        self.add_to_album(cx, a, &pk.ids);
                    }
                }
                DHit::PickNew => self.ask_prompt(cx, PromptFor::NewAlbum(pk.ids)),
                _ => {}
            },
            Dialog::Settings(mut s) => match d {
                DHit::Close => {}
                DHit::FolderRemove(i) => {
                    if let Some(f) = s.folders.get(i as usize) {
                        match library::remove_folder(&self.db, USER, &self.home, &f.path) {
                            Ok(_) => {
                                if let Some(ix) = &mut self.indexer {
                                    ix.send(indexer::Cmd::Roots);
                                }
                                self.load(true);
                                self.relayout(cx);
                            }
                            Err(e) => self.fail("plugin.photos.toast.saveFailed", e),
                        }
                    }
                    self.open_settings(cx);
                }
                DHit::AddFolder => {
                    self.dialog = Some(Dialog::Settings(s));
                    self.ask_add_folder(cx);
                }
                DHit::Drives => {
                    s.drives = !s.drives;
                    let _ = library::set_setting(&self.db, USER, "include_drives", if s.drives { "1" } else { "0" });
                    if let Some(ix) = &mut self.indexer {
                        ix.send(indexer::Cmd::Roots);
                    }
                    self.dialog = Some(Dialog::Settings(s));
                    self.open_settings(cx);
                }
                DHit::Places => {
                    s.places = !s.places;
                    let _ = library::set_setting(&self.db, USER, "online_places", if s.places { "1" } else { "0" });
                    if s.places {
                        if let Some(ix) = &mut self.indexer {
                            ix.send(indexer::Cmd::Places);
                        }
                    }
                    self.dialog = Some(Dialog::Settings(s));
                }
                DHit::Rescan => self.scan_now(cx, true),
                _ => self.dialog = Some(Dialog::Settings(s)),
            },
        }
    }

    // ---------- keys ----------

    pub fn on_key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if let Some((fc, _)) = &mut self.chooser {
            let e = fc.key(k);
            return self.chooser_event(cx, e);
        }
        if let Some(took) = self.tags.key(k) {
            self.tags_did(cx, took);
            return;
        }
        if self.menu.is_some() {
            if k.code == code::ESC {
                if let Some(r) = self.close_menu() {
                    cx.mark_area(self.id, r);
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
                other => {
                    if k.code == code::ESC {
                        cx.mark(self.id);
                    } else {
                        self.dialog = Some(other);
                    }
                }
            }
            return;
        }
        if self.face_key(cx, k) {
            return;
        }
        if self.editor.is_some() {
            self.editor_key(cx, k);
            return;
        }
        if self.viewer.is_some() {
            self.viewer_key(cx, k);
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
        let letter = k.letter.map(|c| c.to_ascii_lowercase());
        match (k.code, letter) {
            (_, Some('f')) if k.ctrl => {
                self.search.focused = true;
                self.relayout(cx);
            }
            (_, Some('a')) if k.ctrl && self.view.is_grid() => {
                self.selecting = true;
                self.sel = self.rows.iter().map(|r| r.id).collect();
                self.relayout(cx);
            }
            (code::ESC, _) => {
                if self.selecting {
                    self.set_selecting(cx, false);
                } else if self.view.prev.is_some() {
                    self.go_back(cx);
                }
            }
            (code::DELETE, _) if self.selecting && !self.sel.is_empty() => {
                let sel = self.selected();
                if self.view.kind == Kind::Trash {
                    self.ask_confirm(cx, ConfirmFor::DeleteForever(sel));
                } else {
                    self.trash(cx, sel);
                }
            }
            (code::PAGE_DOWN, _) | (code::PAGE_UP, _) => {
                let dy = self.lay.body.3 * 0.9 * if k.code == code::PAGE_DOWN { 1.0 } else { -1.0 };
                if self.scroll.by(dy) {
                    self.mark_scrolled(cx);
                }
            }
            (code::HOME, _) => {
                self.scroll.jump(0.0);
                self.mark_page(cx);
            }
            (code::END, _) => {
                self.scroll.jump(f32::MAX);
                self.mark_page(cx);
            }
            (_, Some('+')) | (_, Some('=')) => self.set_level(cx, self.level.step(1)),
            (_, Some('-')) => self.set_level(cx, self.level.step(-1)),
            _ => {}
        }
    }

    // ---------- test hooks ----------

    /// `debug …` messages for the screenshot tests and the measurements:
    /// `section <kind>`, `level year|month|day`, `scroll <dy>` (a glide),
    /// `jump <y>`, `open <index>`, `info`, `slideshow`, `zoom <factor>`,
    /// `edit`, `mode crop|adjust`, `dial <i> <value>`, `ratio <i>`,
    /// `select <i>[,<i>…]`, `menu <index>`, `settings`, `pick`, `album <i>`,
    /// `search <text>`, `stats` (decode times and memory on stderr), `close`.
    pub fn debug(&mut self, cx: &mut Cx<Self>, d: &str) {
        let (verb, arg) = d.split_once(' ').unwrap_or((d, ""));
        match verb {
            "section" => {
                if let Some(s) = SECTIONS.iter().find(|s| s.2.ends_with(arg)) {
                    self.set_view(cx, View::section(s.0), false);
                }
            }
            "level" => {
                if let Some(l) = Level::parse(arg) {
                    self.set_level(cx, l);
                }
            }
            "scroll" => {
                let dy: f32 = arg.parse().unwrap_or(400.0);
                if self.scroll.by(dy) {
                    self.mark_scrolled(cx);
                }
            }
            "jump" => {
                self.scroll.jump(arg.parse().unwrap_or(0.0));
                cx.mark(self.id);
            }
            "open" => {
                let i: usize = arg.parse().unwrap_or(0);
                self.open_viewer(cx, i, false);
            }
            "info" => self.viewer_act(cx, Act::Info),
            "slideshow" => self.viewer_act(cx, Act::Slideshow),
            "zoom" => {
                if let Some(v) = &mut self.viewer {
                    let s = v.lay.stage;
                    let z = v.iv.zoom() * arg.parse::<f32>().unwrap_or(2.0);
                    v.iv.zoom_at(z, s.0 + s.2 / 2.0, s.1 + s.3 / 2.0);
                    v.settle_at = Some(Instant::now());
                    cx.mark(self.id);
                }
            }
            "edit" => {
                if let Some(id) = self.viewer.as_ref().map(|v| v.id).or_else(|| self.rows.first().map(|r| r.id)) {
                    self.open_editor(cx, id);
                }
            }
            "mode" => self.set_mode(cx, if arg == "crop" { crate::editor::Mode::Crop } else { crate::editor::Mode::Adjust }),
            "dial" => {
                let mut it = arg.split_whitespace();
                let (i, v) = (it.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0), it.next().and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0));
                if let Some(e) = &mut self.editor {
                    e.push_undo();
                    e.dials[i.min(7)].set(v);
                    e.recipe.dials[i.min(7)] = e.dials[i.min(7)].value();
                    if let Some(th) = &mut self.thumbs {
                        e.request_render(th);
                    }
                    let (w, h) = (self.w, self.h);
                    e.layout(&self.text, w, h);
                    if self.face.is_some() {
                        return self.edited(cx);
                    }
                    cx.mark(self.id);
                }
            }
            "ratio" => self.set_ratio(cx, arg.parse().unwrap_or(0)),
            "select" => {
                self.selecting = true;
                self.sel.clear();
                for i in arg.split(',').filter_map(|s| s.trim().parse::<usize>().ok()) {
                    if let Some(r) = self.rows.get(i) {
                        self.sel.insert(r.id);
                    }
                }
                self.relayout(cx);
            }
            "menu" => {
                let i: usize = arg.parse().unwrap_or(0);
                let r = self.hits.iter().find(|(_, h)| *h == Hit::Cell(i as u32)).map(|(r, _)| *r).unwrap_or((self.w / 2.0, self.h / 2.0, 0.0, 0.0));
                self.cell_menu(cx, i, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
            }
            "settings" => self.open_settings(cx),
            "pick" => {
                let ids = self.rows.first().map(|r| vec![r.id]).unwrap_or_default();
                self.open_pick(cx, ids);
            }
            "album" => {
                self.load_albums();
                if let Some(a) = self.albums.get(arg.parse::<usize>().unwrap_or(0)) {
                    let next = View { kind: Kind::Album(a.id), title: a.name.clone(), filter: Default::default(), prev: None };
                    self.set_view(cx, next, true);
                }
            }
            "search" => {
                self.search.set(arg);
                self.run_search(cx);
            }
            "stats" => self.print_stats(),
            "close" => {
                if self.editor.is_some() {
                    self.close_editor(cx);
                } else if self.viewer.is_some() {
                    self.close_viewer(cx);
                } else {
                    self.dialog = None;
                    self.menu = None;
                    cx.mark(self.id);
                }
            }
            _ => {}
        }
    }

    fn print_stats(&self) {
        let Some(th) = &self.thumbs else { return };
        let s = th.stats.lock().map(|s| *s).unwrap_or_default();
        let avg = |(n, t): (u32, f32)| if n > 0 { t / n as f32 } else { 0.0 };
        let (grid, full) = th.held();
        eprintln!(
            "lite-photos: stats: items {} | thumbs cached {} avg {:.1} ms, made {} avg {:.1} ms | full {} avg {:.1} ms | preview {} avg {:.1} ms | held grid {:.1} MB, viewer {:.1} MB | list {:.1} ms",
            self.rows.len(),
            s.thumbs_cached.0,
            avg(s.thumbs_cached),
            s.thumbs_made.0,
            avg(s.thumbs_made),
            s.full.0,
            avg(s.full),
            s.render.0,
            avg(s.render),
            grid as f32 / 1048576.0,
            full as f32 / 1048576.0,
            self.list_ms
        );
    }
}

/// Unused rectangles keep their type in one place.
#[allow(dead_code)]
fn _r(_: R) {}
