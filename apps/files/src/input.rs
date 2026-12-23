//! What the window does: pointer and keys, the menus and their commands, the
//! dialogs, and the answers of the worker threads.

use std::collections::HashSet;
use std::time::Instant;

use lite_files_core::bookmarks;
use lite_ui::app::{Cx, Id, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::dialog::{Confirm, DialogEvent, Prompt};
use lite_ui::field::{self, FieldEvent};
use lite_ui::geom::inflate;
use lite_ui::i18n;
use lite_ui::keys::code;
use lite_ui::menu::{Click, ContextMenu, Entry as MEntry, Item};
use lite_ui::chrome::{MenuEntry, Spot, Title};
use lite_ui::transport::{self, Part};
use lite_ui::{inside, Key, R};

use crate::jobs::{Job, Kind, Out};
use crate::model::{self, ClipOp, Entry, SortKey, TypeFilter, RECENT};
use crate::ops::{self, OpError};
use crate::look::{self, PDrag, PHit};
use crate::{t, view, ConfirmFor, DHit, Dialog, Drag, Files, Hit, MenuFor, Pane, PlaceKind, PromptFor, Props, ViewMode, DOUBLE_CLICK, HEADER, ROW, SEARCH_DELAY, USER};

/// Menu item ids.
pub mod cmd {
    pub const OPEN: u32 = 1;
    pub const PREVIEW: u32 = 2;
    pub const COPY: u32 = 3;
    pub const CUT: u32 = 4;
    pub const PASTE: u32 = 5;
    pub const RENAME: u32 = 6;
    pub const TRASH: u32 = 7;
    pub const DELETE: u32 = 8;
    pub const RESTORE: u32 = 9;
    pub const EXTRACT: u32 = 10;
    pub const CONTENTS: u32 = 11;
    pub const BOOKMARK: u32 = 12;
    pub const PROPS: u32 = 13;
    pub const NEW_FOLDER: u32 = 14;
    pub const SELECT: u32 = 15;
    pub const DONE: u32 = 16;
    pub const SELECT_ALL: u32 = 17;
    pub const HIDDEN: u32 = 18;
    pub const EMPTY_TRASH: u32 = 19;
    pub const VIEW_GRID: u32 = 20;
    pub const VIEW_LIST: u32 = 21;
    pub const TOGGLE_VIEW: u32 = 22;
    pub const AUTOMOUNT: u32 = 23;
    pub const COPY_PATH: u32 = 24;
    pub const SHOW_IN_FOLDER: u32 = 25;
    pub const SORT_NAME: u32 = 26;
    pub const SORT_SIZE: u32 = 27;
    pub const SORT_MODIFIED: u32 = 28;
    pub const SORT_ASC: u32 = 29;
    pub const SORT_DESC: u32 = 30;
    pub const BM_OPEN: u32 = 31;
    pub const BM_RENAME: u32 = 32;
    pub const BM_REMOVE: u32 = 33;
    pub const VOL_OPEN: u32 = 34;
    pub const VOL_EJECT: u32 = 35;
    pub const SHARE_LINK: u32 = 36;
    pub const SHARED_LINKS: u32 = 37;
    pub const SHARING: u32 = 38;
    /// The preview at the side.
    pub const PANEL: u32 = 39;
    pub const SET_BACKGROUND: u32 = 40;
    /// + crumb index.
    pub const PARENT: u32 = 2000;
    /// + format index (zip, tar.gz, tar).
    pub const COMPRESS: u32 = 3000;
    /// + filter index.
    pub const FILTER: u32 = 4000;
    /// + app index.
    pub const OPEN_WITH: u32 = 1000;
    /// + app index: the type opens with it from now on.
    pub const ALWAYS: u32 = 5000;
    pub const ALWAYS_AUTO: u32 = 5999;
}

pub const FORMATS: [(&str, &str); 3] = [("zip", ".zip"), ("tar.gz", ".tar.gz"), ("tar", ".tar")];

fn item(id: u32, key: &'static str, icon: &'static str) -> MEntry {
    MEntry::Item(Item::new(id, t(key), icon))
}

fn danger(id: u32, key: &'static str, icon: &'static str, disabled: bool) -> MEntry {
    let mut it = Item::new(id, t(key), icon).disabled(disabled);
    it.danger = true;
    MEntry::Item(it)
}

fn check(id: u32, key: &'static str, icon: &'static str, on: bool) -> MEntry {
    MEntry::Item(Item::new(id, t(key), icon).checked(on))
}

fn plain(id: u32, label: String, on: bool) -> MEntry {
    MEntry::Item(Item { id, label, checked: on, ..Item::default() })
}

/// Where the window menu's place rows start (above every command id).
const PLACE_BASE: u32 = 1 << 20;
/// Back and Forward, which no menu of the window has.
const GO_BACK: u32 = PLACE_BASE - 2;
const GO_FORWARD: u32 = PLACE_BASE - 1;

impl Files {
    /// The menus in the top bar: File, Edit and View are the entry menu's and the
    /// More menu's commands (the ids are theirs), Go the history and the places
    /// (after `PLACE_BASE`).
    pub fn window_menu_entries(&self) -> Vec<MenuEntry> {
        use Title::{App, Edit, File, Go, View};
        let row = |id, key: &'static str, icon| MenuEntry::action(id, t(key), Some(icon));
        let targets = self.targets();
        let (one, none) = (targets.len() == 1, targets.is_empty());
        let trashed = model::is_trash(&self.cwd);
        let mut v = vec![
            row(cmd::AUTOMOUNT, "plugin.files.menu.automount", "ui/usb-drive").on(self.automount).disabled(!self.can_mount).at(Spot::new(App)),
            row(cmd::SHARING, "settings.remote.share.heading", "ui/settings").at(Spot::new(App)),
            row(cmd::NEW_FOLDER, "plugin.files.menu.newFolder", "ui/folder-plus").at(Spot::new(File).keys("Ctrl+Shift+N")),
            row(cmd::OPEN, "plugin.files.ctx.open", "ui/expand").disabled(!one).at(Spot::new(File).keys("Enter").line()),
            row(cmd::PREVIEW, "plugin.files.ctx.preview", "ui/eye").disabled(!one).at(Spot::new(File)),
            row(cmd::PROPS, "plugin.files.ctx.properties", "ui/info").disabled(self.cwd == RECENT && none).at(Spot::new(File)),
        ];
        if trashed {
            v.push(row(cmd::RESTORE, "plugin.files.ctx.restore", "ui/undo").disabled(none).at(Spot::new(File).line()));
            v.push(row(cmd::DELETE, "plugin.files.ctx.deletePermanently", "ui/trash").disabled(none).at(Spot::new(File).keys("Del")));
        } else {
            v.push(row(cmd::RENAME, "plugin.files.ctx.rename", "ui/pencil").disabled(!one).at(Spot::new(File).keys("F2").line()));
            v.push(row(cmd::TRASH, "plugin.files.ctx.moveToTrash", "ui/trash").disabled(none).at(Spot::new(File).keys("Del")));
        }
        v.push(row(cmd::SHARED_LINKS, "plugin.files.menu.sharedLinks", "ui/link").at(Spot::new(File).line()));
        v.push(row(cmd::EMPTY_TRASH, "plugin.files.menu.emptyTrash", "ui/trash").disabled(!trashed).at(Spot::new(File)));

        v.push(row(cmd::CUT, "plugin.files.ctx.cut", "ui/scissors").disabled(none || trashed).at(Spot::new(Edit).keys("Ctrl+X")));
        v.push(row(cmd::COPY, "plugin.files.ctx.copy", "ui/copy").disabled(none || trashed).at(Spot::new(Edit).keys("Ctrl+C")));
        v.push(row(cmd::PASTE, "plugin.files.ctx.paste", "ui/clipboard").disabled(self.clip.is_none() || trashed).at(Spot::new(Edit).keys("Ctrl+V")));
        v.push(row(cmd::SELECT_ALL, "plugin.files.ctx.selectAll", "ui/select-all").at(Spot::new(Edit).keys("Ctrl+A").line()));
        v.push(if self.select_mode { row(cmd::DONE, "plugin.files.toolbar.done", "ui/check") } else { row(cmd::SELECT, "plugin.files.menu.select", "ui/check") }.at(Spot::new(Edit)));

        v.push(row(cmd::VIEW_GRID, "plugin.files.view.grid", "ui/grid").on(self.view == ViewMode::Grid).at(Spot::new(View).keys("Ctrl+2")));
        v.push(row(cmd::VIEW_LIST, "plugin.files.view.list", "ui/list").on(self.view == ViewMode::List).at(Spot::new(View).keys("Ctrl+1")));
        if self.lay.panel_toggle.2 > 0.0 {
            v.push(row(cmd::PANEL, "plugin.files.ctx.preview", "ui/eye").on(self.panel).at(Spot::new(View)));
        }
        let keys = ["plugin.files.filter.all", "plugin.files.filter.photo", "plugin.files.filter.video", "plugin.files.filter.doc"];
        for (i, (f, key)) in TypeFilter::ALL.iter().zip(keys).enumerate() {
            let spot = Spot::new(View).sub(t("plugin.files.filter.label"));
            v.push(MenuEntry::action(cmd::FILTER + i as u32, t(key), None).on(*f == self.filter).at(if i == 0 { spot.line() } else { spot }));
        }
        if self.view == ViewMode::List {
            let sort = |id, key: &'static str, on| MenuEntry::action(id, t(key), None).on(on).at(Spot::new(View).sub(t("plugin.files.menu.sortBy")));
            v.push(sort(cmd::SORT_NAME, "plugin.files.column.name", self.sort == SortKey::Name));
            v.push(sort(cmd::SORT_SIZE, "plugin.files.column.size", self.sort == SortKey::Size));
            v.push(sort(cmd::SORT_MODIFIED, "plugin.files.column.modified", self.sort == SortKey::Modified));
            v.push(sort(cmd::SORT_ASC, "plugin.files.sort.ascending", !self.desc));
            v.push(sort(cmd::SORT_DESC, "plugin.files.sort.descending", self.desc));
        }
        v.push(row(cmd::HIDDEN, "plugin.files.menu.showHidden", "ui/eye").on(self.hidden).at(Spot::new(View).keys("Ctrl+H").line()));

        v.push(row(GO_BACK, "plugin.files.toolbar.back", "ui/chevron-left").disabled(self.history.back.is_empty()).at(Spot::new(Go).keys("Alt+←")));
        v.push(row(GO_FORWARD, "plugin.files.toolbar.forward", "ui/chevron-right").disabled(self.history.forward.is_empty()).at(Spot::new(Go).keys("Alt+→")));
        // The rail's gaps are lines here.
        let mut gap = true;
        for (i, p) in self.places.iter().enumerate() {
            if p.kind == PlaceKind::Sep {
                gap = true;
                continue;
            }
            let spot = if std::mem::take(&mut gap) { Spot::new(Go).line() } else { Spot::new(Go) };
            v.push(MenuEntry::section(PLACE_BASE + i as u32, p.label.as_str(), Some(p.icon), p.path == self.cwd).at(spot));
        }
        v
    }

    /// Runs a row of [`Files::window_menu_entries`].
    pub fn window_menu_do(&mut self, cx: &mut Cx<Self>, id: u32) {
        match id {
            GO_BACK => self.go_back(cx),
            GO_FORWARD => self.go_forward(cx),
            id if id >= PLACE_BASE => self.press_place(cx, (id - PLACE_BASE) as usize, false, 0.0, 0.0),
            cmd::OPEN | cmd::PREVIEW | cmd::PROPS | cmd::RESTORE | cmd::DELETE | cmd::RENAME | cmd::TRASH | cmd::CUT | cmd::COPY => {
                let t = self.targets();
                self.command(cx, id, MenuFor::Entries(t));
            }
            _ => self.command(cx, id, MenuFor::App),
        }
        cx.mark(self.id);
    }

    // ---------- hits ----------

    pub fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let from = if !self.dialogs.is_empty() { self.modal_from.min(self.hits.len()) } else { 0 };
        let h = self.hits[from..].iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h);
        match h {
            Some(Hit::Content) if self.dialogs.is_empty() => Some(self.entry_at(x, y).map(|i| Hit::Entry(i as u32)).unwrap_or(Hit::Content)),
            h => h,
        }
    }

    /// The entry under (x, y) in the folder's body.
    pub fn entry_at(&self, x: f32, y: f32) -> Option<usize> {
        let b = self.lay.body;
        if !inside(b, x, y) || !self.folder_live() {
            return None;
        }
        let off = self.scroll.offset();
        match self.view {
            ViewMode::List => {
                let k = ((y - b.1 - 4.0 + off) / ROW).floor();
                if k < 0.0 || x < b.0 + 8.0 || x > b.0 + b.2 - 8.0 {
                    return None;
                }
                self.order.get(k as usize).copied()
            }
            ViewMode::Grid => self.gallery.hit(x, y - b.1 + off).map(|c| c.idx),
        }
    }

    /// Whether the folder pane takes input (stacked: only on top).
    pub fn folder_live(&self) -> bool {
        !self.panes.is_stacked() || self.panes.top() == Pane::Folder
    }

    /// The entries a command acts on: the selection, in screen order.
    pub fn targets(&self) -> Vec<String> {
        self.order.iter().map(|&i| &self.entries[i]).filter(|e| self.sel.contains(&e.rel)).map(|e| e.rel.clone()).collect()
    }

    fn order_rels(&self) -> Vec<&str> {
        self.order.iter().map(|&i| self.entries[i].rel.as_str()).collect()
    }

    // ---------- pointer ----------

    pub fn on_pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => self.motion(cx, x, y),
            Pointer::Leave => {
                for h in self.fx.hover(None) {
                    self.mark_hit(cx, h);
                }
            }
            Pointer::Release { .. } => self.release(cx),
            Pointer::Press { button: button @ (BTN_LEFT | BTN_RIGHT), x, y } => {
                if self.panes.running() {
                    self.panes.settle();
                    self.layout();
                    cx.mark(id);
                    return;
                }
                if let Some((m, _)) = &mut self.menu {
                    match m.click(&self.text, x, y) {
                        Click::Item(item) => {
                            let what = self.menu.as_ref().map(|(_, w)| w.clone());
                            self.mark_menu(cx);
                            let apps = std::mem::take(&mut self.menu_apps);
                            self.menu = None;
                            self.menu_apps = apps;
                            if let Some(w) = what {
                                self.command(cx, item, w);
                            }
                            self.menu_apps.clear();
                        }
                        Click::Inside => {}
                        Click::Outside => {
                            self.mark_menu(cx);
                            self.close_menu();
                        }
                    }
                    return;
                }
                match self.hit_at(x, y) {
                    Some(h) => self.press(cx, h, x, y, button),
                    None if y < HEADER && self.dialogs.is_empty() => {
                        self.blur(cx);
                        cx.begin_move(id);
                    }
                    None => {}
                }
            }
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if self.menu.is_some() {
                    return;
                }
                let at_panel = self.dialogs.is_empty() && inside(self.lay.panel, x, y);
                if at_panel || matches!(self.dialogs.last(), Some(Dialog::Look(_))) {
                    let ctrl = cx.modifiers().0;
                    if self.preview.wheel(dy, x, y, ctrl) {
                        self.mark_preview(cx);
                    }
                    return;
                }
                if matches!(self.dialogs.last(), Some(Dialog::Share(_))) {
                    return self.share_scroll(cx, dy);
                }
                if !self.dialogs.is_empty() {
                    return;
                }
                if inside(self.lay.side, x, y) && (!self.panes.is_stacked() || self.panes.top() == Pane::Places) {
                    if self.side_scroll.by(dy) {
                        cx.mark_area(self.id, self.lay.side);
                    }
                } else if inside(self.lay.body, x, y) && self.folder_live() && self.scroll.by(dy) {
                    cx.mark_area(self.id, self.lay.body);
                }
            }
            _ => {}
        }
    }

    fn mark_menu(&self, cx: &mut Cx<Self>) {
        if let Some((m, _)) = &self.menu {
            cx.mark_area(self.id, inflate(m.area(), 16.0));
        }
    }

    fn motion(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        self.pointer = (x, y);
        if let Some((m, _)) = &mut self.menu {
            if m.pointer(&self.text, x, y) {
                let r = m.area();
                cx.mark_area(self.id, inflate(r, 16.0));
            }
            return;
        }
        match self.drag.clone() {
            Drag::Pressed { idx, x: px, y: py } => {
                if (x - px).abs() + (y - py).abs() > 8.0 && !self.select_mode {
                    let rel = self.entries[idx].rel.clone();
                    if !self.sel.contains(&rel) {
                        self.sel.only(&rel);
                    }
                    if !model::is_trash(&self.cwd) || true {
                        self.drag = Drag::Move { x, y, target: None };
                        self.drag_to(cx, x, y);
                    }
                }
                return;
            }
            Drag::Move { x: ox, y: oy, .. } => {
                cx.mark_area(self.id, view::drag_area(self, ox, oy));
                // Out of the window the files go on to another program.
                if x < 0.0 || y < 0.0 || x > self.w || y > self.h {
                    let files: Vec<_> = self.targets().iter().filter_map(|r| model::abs(&self.home, r)).filter(|p| p.exists()).collect();
                    if cx.drag_files(self.id, files) {
                        self.drag = Drag::None;
                        cx.mark(self.id);
                        return;
                    }
                }
                self.drag_to(cx, x, y);
                return;
            }
            Drag::Band { x0, y0, base, .. } => {
                let b = self.lay.body;
                let off = self.scroll.offset();
                let (x1, y1) = (x.clamp(b.0, b.0 + b.2), (y.clamp(b.1, b.1 + b.3)) - b.1 + off);
                self.drag = Drag::Band { x0, y0, x1, y1, base: base.clone() };
                self.band_select(&base, x0, y0, x1, y1);
                // Near the edges the folder scrolls on.
                if y < b.1 + 16.0 {
                    self.scroll.by(-24.0);
                } else if y > b.1 + b.3 - 16.0 {
                    self.scroll.by(24.0);
                }
                cx.mark_area(self.id, b);
                cx.mark_area(self.id, self.lay.status);
                return;
            }
            Drag::Preview(d) => return self.preview_drag(cx, d, x, y),
            Drag::None => {}
        }
        let h = self.hit_at(x, y).filter(|h| !matches!(h, Hit::Modal | Hit::Content | Hit::Look(PHit::Body)));
        for c in self.fx.hover(h) {
            self.mark_hit(cx, c);
        }
    }

    /// The drop target under (x, y) while moving: a folder not being moved,
    /// or a place.
    fn drag_to(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        let mut target = None;
        if let Some(i) = self.entry_at(x, y) {
            let e = &self.entries[i];
            if e.dir && !self.sel.contains(&e.rel) {
                target = Some(e.rel.clone());
            }
        } else if let Some(Hit::Place(i)) = self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h) {
            if let Some(p) = self.places.get(i as usize) {
                if p.kind != PlaceKind::Sep && p.path != RECENT && !self.targets().contains(&p.path) {
                    target = Some(p.path.clone());
                }
            }
        }
        self.drag = Drag::Move { x, y, target };
        cx.mark_area(self.id, view::drag_area(self, x, y));
        cx.mark_area(self.id, self.lay.body);
        cx.mark_area(self.id, self.lay.side);
    }

    fn band_select(&mut self, base: &HashSet<String>, x0: f32, y0: f32, x1: f32, y1: f32) {
        let (ax, bx) = (x0.min(x1), x0.max(x1));
        let (ay, by) = (y0.min(y1), y0.max(y1));
        let mut inside_v: Vec<String> = Vec::new();
        match self.view {
            ViewMode::List => {
                let b = self.lay.body;
                if bx >= b.0 + 8.0 && ax <= b.0 + b.2 - 8.0 {
                    for (k, &i) in self.order.iter().enumerate() {
                        let top = 4.0 + k as f32 * ROW;
                        if top + ROW > ay && top < by {
                            inside_v.push(self.entries[i].rel.clone());
                        }
                    }
                }
            }
            ViewMode::Grid => {
                for c in self.gallery.visible(ay, by) {
                    let (cx_, cy_, w, h) = c.bounds();
                    if cx_ + w > ax && cx_ < bx && cy_ + h > ay && cy_ < by {
                        inside_v.push(self.entries[c.idx].rel.clone());
                    }
                }
            }
        }
        let refs: Vec<&str> = inside_v.iter().map(String::as_str).collect();
        self.sel.band(base, &refs);
    }

    fn release(&mut self, cx: &mut Cx<Self>) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Move { target: Some(dest), .. } => {
                let (ctrl, _) = cx.modifiers();
                let rels = self.targets();
                if dest == crate::TRASH || model::is_trash(&dest) {
                    self.ask_delete(cx, rels);
                } else {
                    let op = if ctrl { ClipOp::Copy } else { ClipOp::Cut };
                    let clip = ops::clip_of(&self.home, &rels, op);
                    self.paste_clip(&clip, &dest);
                }
                cx.mark(self.id);
            }
            Drag::Move { .. } | Drag::Band { .. } => cx.mark(self.id),
            Drag::Preview(PDrag::Seek(_)) => {
                self.preview.drag_seek(cx, self.id, None);
                self.mark_preview(cx);
            }
            _ => {}
        }
    }

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit, x: f32, y: f32, button: u32) {
        if !matches!(hit, Hit::Search | Hit::SearchClear) && self.search.focused {
            self.blur(cx);
        }
        let right = button == BTN_RIGHT;
        match hit {
            Hit::Back => self.go_back(cx),
            Hit::Fwd => self.go_forward(cx),
            Hit::Crumb(i) => {
                if let Some((_, path)) = self.lay.crumb_items.get(i as usize).cloned() {
                    self.navigate(cx, &path);
                }
            }
            Hit::PathMenu => {
                let r = self.hits.iter().find(|(_, h)| *h == Hit::PathMenu).map(|(r, _)| *r).unwrap_or(self.lay.path_menu);
                self.open_path_menu(cx, r);
            }
            Hit::Search => {
                if self.lay.search.2 <= 40.0 {
                    // The compact icon opens the field.
                    self.search.focused = true;
                    self.relayout(cx);
                    return;
                }
                self.search.focused = true;
                let parts = field::search_parts(self.lay.search, !self.search.is_empty());
                self.search.click(&self.text, parts.field, x, 13.5);
                cx.mark_area(self.id, inflate(self.lay.search, 2.0));
            }
            Hit::SearchClear => {
                self.search.set("");
                self.search.focused = true;
                self.exit_search(cx);
            }
            Hit::Filter(i) => self.set_filter(cx, TypeFilter::ALL[i as usize]),
            Hit::ViewToggle => self.set_view(cx, if self.view == ViewMode::Grid { ViewMode::List } else { ViewMode::Grid }),
            Hit::ViewMenu => {
                let r = self.lay.view_menu;
                let entries = self.view_entries();
                self.open_menu(cx, entries, MenuFor::View, Some(r), x, y);
            }
            Hit::More => {
                let r = self.lay.more;
                let entries = self.app_entries();
                self.open_menu(cx, entries, MenuFor::App, Some(r), x, y);
            }
            Hit::Done => self.set_select_mode(cx, false),
            Hit::PaneBack => {
                self.panes.back();
                self.relayout(cx);
            }
            Hit::Place(i) => self.press_place(cx, i as usize, right, x, y),
            Hit::Unpin(i) => {
                if let Some(p) = self.places.get(i as usize).cloned() {
                    self.toggle_bookmark(&p.path, false);
                    self.relayout(cx);
                }
            }
            Hit::Eject(i) => self.eject(cx, i as usize),
            Hit::RailToggle => {
                self.places_open = !self.places_open;
                self.save_settings();
                self.relayout(cx);
            }
            Hit::Col(i) => {
                let key = [SortKey::Name, SortKey::Size, SortKey::Modified][i as usize];
                if self.sort == key {
                    self.desc = !self.desc;
                } else {
                    self.sort = key;
                    self.desc = false;
                }
                self.save_settings();
                self.reorder();
                self.relayout(cx);
            }
            Hit::Entry(i) => self.press_entry(cx, i as usize, right, x, y),
            Hit::Content => {
                if right {
                    if !cx.modifiers().0 {
                        self.sel.clear();
                    }
                    let entries = self.entry_entries(&[]);
                    self.open_menu(cx, entries, MenuFor::Entries(Vec::new()), None, x, y);
                    return;
                }
                let (ctrl, _) = cx.modifiers();
                let base = if ctrl { self.sel.set.clone() } else { HashSet::new() };
                if !ctrl {
                    self.sel.clear();
                }
                let off = self.scroll.offset();
                let cy = y - self.lay.body.1 + off;
                self.drag = Drag::Band { x0: x, y0: cy, x1: x, y1: cy, base };
                cx.mark_area(self.id, self.lay.body);
                cx.mark_area(self.id, self.lay.status);
            }
            Hit::Dlg(d) => self.press_dialog(cx, d, x, y),
            Hit::Share(sh) => self.share_press(cx, sh, x),
            Hit::PanelToggle => self.toggle_panel(cx),
            Hit::Look(p) if !right => self.press_preview(cx, p, x, y),
            // Beside the quick look: it closes.
            Hit::Modal if matches!(self.dialogs.last(), Some(Dialog::Look(_))) => self.pop_dialog(cx),
            Hit::Look(_) | Hit::Modal => {}
        }
    }

    fn press_place(&mut self, cx: &mut Cx<Self>, i: usize, right: bool, x: f32, y: f32) {
        let Some(p) = self.places.get(i).cloned() else { return };
        match (p.kind, right) {
            (PlaceKind::Bookmark, true) => {
                let exists = self.bookmarks.iter().any(|(b, _, e)| *b == p.path && *e);
                let entries = vec![
                    MEntry::Item(Item::new(cmd::BM_OPEN, t("plugin.files.ctx.open"), "ui/expand").disabled(!exists)),
                    item(cmd::BM_RENAME, "plugin.files.bookmark.rename", "ui/pencil"),
                    MEntry::Separator,
                    item(cmd::BM_REMOVE, "plugin.files.bookmark.remove", "ui/close"),
                ];
                self.open_menu(cx, entries, MenuFor::Bookmark(p.path), None, x, y);
            }
            (PlaceKind::Volume(v), true) => {
                let mut entries = vec![item(cmd::VOL_OPEN, "plugin.files.volume.open", "ui/expand")];
                if self.volumes.get(v).is_some_and(|v| v.mounted || v.can_eject) {
                    let label = i18n::tf("plugin.files.volume.eject", &[("name", &p.label)]);
                    entries.push(MEntry::Item(Item::new(cmd::VOL_EJECT, label, "ui/eject").disabled(!self.can_mount)));
                }
                self.open_menu(cx, entries, MenuFor::Volume(v), None, x, y);
            }
            (_, true) => {}
            (PlaceKind::Volume(v), false) => self.open_volume(cx, v),
            (PlaceKind::Bookmark, false) if !self.bookmarks.iter().any(|(b, _, e)| *b == p.path && *e) => {
                self.error(t("plugin.files.bookmark.missing").to_string());
            }
            _ => self.navigate(cx, &p.path),
        }
    }

    fn press_entry(&mut self, cx: &mut Cx<Self>, idx: usize, right: bool, x: f32, y: f32) {
        let rel = self.entries[idx].rel.clone();
        let (ctrl, shift) = cx.modifiers();
        if right {
            // Right-clicking an unselected entry acts on that entry (GNOME's way).
            if !self.sel.contains(&rel) {
                self.sel.only(&rel);
            }
            cx.mark_area(self.id, self.lay.body);
            let targets = self.targets();
            let entries = self.entry_entries(&targets);
            self.open_menu(cx, entries, MenuFor::Entries(targets), None, x, y);
            return;
        }
        if self.select_mode {
            self.sel.toggle(&rel);
        } else {
            let double = self.last_click.is_some_and(|(at, i)| i == idx && at.elapsed() < DOUBLE_CLICK);
            if double && !ctrl && !shift {
                self.last_click = None;
                self.open_entry(cx, idx);
                return;
            }
            let order: Vec<String> = self.order_rels().into_iter().map(str::to_string).collect();
            let order: Vec<&str> = order.iter().map(String::as_str).collect();
            let k = order.iter().position(|r| *r == rel).unwrap_or(0);
            let keep_multi = self.sel.contains(&rel) && self.sel.len() > 1 && !ctrl && !shift;
            if !keep_multi {
                self.sel.click(&order, k, ctrl, shift);
            }
            self.last_click = Some((Instant::now(), idx));
            self.drag = Drag::Pressed { idx, x, y };
        }
        cx.mark_area(self.id, self.lay.body);
        cx.mark_area(self.id, self.lay.status);
    }

    // ---------- menus ----------

    pub fn open_menu(&mut self, cx: &mut Cx<Self>, entries: Vec<MEntry>, what: MenuFor, anchor: Option<R>, x: f32, y: f32) {
        let bounds = (self.w, self.h);
        let m = match anchor {
            Some(a) => ContextMenu::open(&self.text, entries, a, bounds),
            None => ContextMenu::at(&self.text, entries, x, y, bounds),
        };
        self.mark_menu(cx);
        self.menu = Some((m, what));
        self.mark_menu(cx);
        self.fx.reset();
    }

    fn sort_entries(&self) -> MEntry {
        let s = |id, k: &'static str, on| plain(id, t(k).to_string(), on);
        MEntry::Submenu(
            Item::new(0, t("plugin.files.menu.sortBy"), "ui/list"),
            vec![
                s(cmd::SORT_NAME, "plugin.files.column.name", self.sort == SortKey::Name),
                s(cmd::SORT_SIZE, "plugin.files.column.size", self.sort == SortKey::Size),
                s(cmd::SORT_MODIFIED, "plugin.files.column.modified", self.sort == SortKey::Modified),
                MEntry::Separator,
                s(cmd::SORT_ASC, "plugin.files.sort.ascending", !self.desc),
                s(cmd::SORT_DESC, "plugin.files.sort.descending", self.desc),
            ],
        )
    }

    fn view_entries(&self) -> Vec<MEntry> {
        let mut v = vec![
            check(cmd::VIEW_GRID, "plugin.files.view.grid", "ui/grid", self.view == ViewMode::Grid),
            check(cmd::VIEW_LIST, "plugin.files.view.list", "ui/list", self.view == ViewMode::List),
            MEntry::Separator,
            check(cmd::HIDDEN, "plugin.files.menu.showHidden", "ui/eye", self.hidden),
        ];
        if self.lay.panel_toggle.2 > 0.0 {
            v.insert(3, check(cmd::PANEL, "plugin.files.ctx.preview", "ui/eye", self.panel));
        }
        if self.view == ViewMode::List {
            v.push(self.sort_entries());
        }
        v
    }

    fn app_entries(&self) -> Vec<MEntry> {
        let trashed = model::is_trash(&self.cwd);
        let mut v = vec![item(cmd::NEW_FOLDER, "plugin.files.menu.newFolder", "ui/folder-plus")];
        if self.clip.is_some() {
            v.push(item(cmd::PASTE, "plugin.files.ctx.paste", "ui/clipboard"));
        }
        v.push(if self.select_mode { item(cmd::DONE, "plugin.files.toolbar.done", "ui/check") } else { item(cmd::SELECT, "plugin.files.menu.select", "ui/select-all") });
        v.push(MEntry::Separator);
        if self.lay.compact {
            // The bar's view switch and type filter live here in a narrow window.
            v.push(check(cmd::VIEW_GRID, "plugin.files.view.grid", "ui/grid", self.view == ViewMode::Grid));
            v.push(check(cmd::VIEW_LIST, "plugin.files.view.list", "ui/list", self.view == ViewMode::List));
            let keys = ["plugin.files.filter.all", "plugin.files.filter.photo", "plugin.files.filter.video", "plugin.files.filter.doc"];
            let items = TypeFilter::ALL.iter().enumerate().map(|(i, f)| plain(cmd::FILTER + i as u32, t(keys[i]).to_string(), *f == self.filter)).collect();
            v.push(MEntry::Submenu(Item::new(0, t("plugin.files.filter.label"), "ui/image"), items));
        } else {
            v.push(MEntry::Item(Item::new(cmd::TOGGLE_VIEW, t("plugin.files.menu.view"), if self.view == ViewMode::Grid { "ui/grid" } else { "ui/list" })));
        }
        v.push(check(cmd::HIDDEN, "plugin.files.menu.showHidden", "ui/eye", self.hidden));
        if self.view == ViewMode::List {
            v.push(self.sort_entries());
        }
        v.push(MEntry::Item(Item::new(cmd::AUTOMOUNT, t("plugin.files.menu.automount"), "ui/usb-drive").checked(self.automount).disabled(!self.can_mount)));
        v.push(MEntry::Separator);
        v.push(item(cmd::SHARED_LINKS, "plugin.files.menu.sharedLinks", "ui/link"));
        v.push(item(cmd::SHARING, "settings.remote.share.heading", "ui/settings"));
        v.push(MEntry::Separator);
        v.push(danger(cmd::EMPTY_TRASH, "plugin.files.menu.emptyTrash", "ui/trash", !trashed));
        v
    }

    fn open_path_menu(&mut self, cx: &mut Cx<Self>, anchor: R) {
        let mut v = Vec::new();
        // Parents hidden from the bar (a narrow one names only the folder on screen).
        let shown: HashSet<usize> = self.lay.crumbs.iter().map(|(_, i)| *i).collect();
        let n = self.lay.crumb_items.len();
        for i in (0..n.saturating_sub(1)).rev() {
            if self.lay.compact || !shown.contains(&i) {
                v.push(MEntry::Item(Item::new(cmd::PARENT + i as u32, self.lay.crumb_items[i].0.clone(), "ui/folder")));
            }
        }
        if !v.is_empty() {
            v.push(MEntry::Separator);
        }
        if self.cwd != RECENT {
            v.push(item(cmd::NEW_FOLDER, "plugin.files.menu.newFolder", "ui/folder-plus"));
            if self.clip.is_some() {
                v.push(item(cmd::PASTE, "plugin.files.ctx.paste", "ui/clipboard"));
            }
            v.push(MEntry::Separator);
            v.push(item(cmd::COPY_PATH, "plugin.files.menu.copyPath", "ui/copy"));
            let can = !model::is_trash(&self.cwd);
            v.push(MEntry::Item(Item::new(cmd::BOOKMARK, t("plugin.files.bookmark.add"), "ui/pin").checked(self.is_bookmarked(&self.cwd)).disabled(!can)));
        }
        v.push(check(cmd::HIDDEN, "plugin.files.menu.showHidden", "ui/eye", self.hidden));
        if self.cwd != RECENT {
            v.push(item(cmd::PROPS, "plugin.files.ctx.properties", "ui/info"));
        }
        self.open_menu(cx, v, MenuFor::Path, Some(anchor), 0.0, 0.0);
    }

    /// The entry menu (LiteAura's `filesContextMenu`, with the clipboard,
    /// Open with and Properties). `targets` empty: the folder itself.
    fn entry_entries(&mut self, targets: &[String]) -> Vec<MEntry> {
        let one = (targets.len() == 1).then(|| self.entry_by_rel(&targets[0]).cloned()).flatten();
        let rel_ctx = targets.first().cloned().unwrap_or_else(|| self.cwd.clone());
        let trashed = model::is_trash(&rel_ctx) || model::is_trash(&self.cwd);
        let on_volume = model::is_volume(&rel_ctx);
        let mut v = Vec::new();
        if let Some(e) = &one {
            v.push(item(cmd::OPEN, "plugin.files.ctx.open", "ui/expand"));
            if !e.dir && !trashed {
                let path = model::abs(&self.home, &e.rel).unwrap_or_default();
                let mime = crate::open::mime_of(&path);
                let mut apps = self.apps.for_mime(&mime);
                apps.truncate(12);
                if !apps.is_empty() {
                    let rows = |first: u32, on: Option<&str>| -> Vec<MEntry> { apps.iter().enumerate().map(|(i, a)| plain(first + i as u32, a.name.clone(), on == Some(a.id.as_str()))).collect() };
                    v.push(MEntry::Submenu(Item::new(0, t("plugin.files.ctx.openWith"), "ui/launcher"), rows(cmd::OPEN_WITH, None)));
                    // Any app may have a file of no known type; none is its default.
                    if mime != lite_core::mime::UNKNOWN {
                        let chosen = self.apps.chosen(&mime).map(|a| a.id);
                        let mut always = vec![plain(cmd::ALWAYS_AUTO, t("lite.files.automatic").to_string(), chosen.is_none()), MEntry::Separator];
                        always.extend(rows(cmd::ALWAYS, chosen.as_deref()));
                        v.push(MEntry::Submenu(Item::new(0, t("lite.files.always_open_with"), "ui/check"), always));
                    }
                    self.menu_apps = apps;
                }
            }
            if !trashed || !e.dir {
                v.push(item(cmd::PREVIEW, "plugin.files.ctx.preview", "ui/eye"));
                if !trashed && lite_core::wallpaper::can_be(e.rel.as_ref()) {
                    v.push(item(cmd::SET_BACKGROUND, "lite.background.set", "ui/monitor"));
                }
            }
            if self.searching || self.cwd == RECENT {
                v.push(item(cmd::SHOW_IN_FOLDER, "plugin.files.ctx.showInFolder", "ui/folder-open"));
            }
            if !trashed {
                v.push(item(cmd::SHARE_LINK, "plugin.files.ctx.shareLink", "ui/link"));
            }
            v.push(MEntry::Separator);
        }
        if !targets.is_empty() && !trashed {
            v.push(item(cmd::COPY, "plugin.files.ctx.copy", "ui/copy"));
            v.push(item(cmd::CUT, "plugin.files.ctx.cut", "ui/scissors"));
        }
        if self.clip.is_some() && !trashed && self.cwd != RECENT && !self.searching {
            v.push(item(cmd::PASTE, "plugin.files.ctx.paste", "ui/clipboard"));
        }
        if !trashed && self.cwd != RECENT {
            v.push(item(cmd::NEW_FOLDER, "plugin.files.menu.newFolder", "ui/folder-plus"));
        }
        v.push(if self.select_mode { item(cmd::DONE, "plugin.files.toolbar.done", "ui/check") } else { item(cmd::SELECT, "plugin.files.menu.select", "ui/select-all") });
        v.push(MEntry::Separator);
        let none = targets.is_empty();
        if trashed {
            v.push(MEntry::Item(Item::new(cmd::RESTORE, t("plugin.files.ctx.restore"), "ui/refresh").disabled(none)));
            v.push(danger(cmd::DELETE, "plugin.files.ctx.deletePermanently", "ui/trash", none));
        } else {
            let before = v.len();
            if let Some(e) = &one {
                if e.is_archive() {
                    v.push(item(cmd::EXTRACT, "plugin.files.archive.extract", "ui/archive"));
                    v.push(item(cmd::CONTENTS, "plugin.files.archive.contents", "ui/eye"));
                }
            }
            if !none {
                let items = FORMATS.iter().enumerate().map(|(i, (_, label))| plain(cmd::COMPRESS + i as u32, label.to_string(), false)).collect();
                v.push(MEntry::Submenu(Item::new(0, t("plugin.files.archive.compress"), "ui/compress"), items));
            }
            let folder = match &one {
                Some(e) if e.dir => Some(e.rel.clone()),
                None if none && self.cwd != RECENT => Some(self.cwd.clone()),
                _ => None,
            };
            if let Some(fd) = folder {
                v.push(MEntry::Item(Item::new(cmd::BOOKMARK, t("plugin.files.bookmark.add"), "ui/pin").checked(self.is_bookmarked(&fd))));
            }
            if v.len() > before {
                v.push(MEntry::Separator);
            }
            if !none {
                v.push(MEntry::Item(Item::new(cmd::RENAME, t("plugin.files.ctx.rename"), "ui/pencil").disabled(targets.len() != 1)));
                if on_volume {
                    v.push(danger(cmd::DELETE, "plugin.files.ctx.deletePermanently", "ui/trash", false));
                } else {
                    v.push(danger(cmd::TRASH, "plugin.files.ctx.moveToTrash", "ui/trash", false));
                }
            }
        }
        v.push(MEntry::Separator);
        if targets.len() <= 1 && self.cwd != RECENT || one.is_some() {
            v.push(item(cmd::PROPS, "plugin.files.ctx.properties", "ui/info"));
        }
        v.push(check(cmd::HIDDEN, "plugin.files.menu.showHidden", "ui/eye", self.hidden));
        if model::is_trash(&self.cwd) {
            v.push(MEntry::Separator);
            v.push(danger(cmd::EMPTY_TRASH, "plugin.files.menu.emptyTrash", "ui/warning", false));
        }
        // No two separators in a row, none at the ends.
        let mut out: Vec<MEntry> = Vec::new();
        for e in v {
            if matches!(e, MEntry::Separator) && (out.is_empty() || matches!(out.last(), Some(MEntry::Separator))) {
                continue;
            }
            out.push(e);
        }
        while matches!(out.last(), Some(MEntry::Separator)) {
            out.pop();
        }
        out
    }

    /// Runs a menu command.
    pub fn command(&mut self, cx: &mut Cx<Self>, id: u32, what: MenuFor) {
        let targets = match &what {
            MenuFor::Entries(t) => t.clone(),
            _ => Vec::new(),
        };
        match id {
            cmd::OPEN => {
                if let Some(i) = targets.first().and_then(|r| self.entries.iter().position(|e| e.rel == *r)) {
                    self.open_entry(cx, i);
                }
            }
            cmd::PREVIEW | cmd::CONTENTS => {
                if let Some(i) = targets.first().and_then(|r| self.entries.iter().position(|e| e.rel == *r)) {
                    self.open_look(cx, i);
                }
            }
            cmd::PANEL => self.toggle_panel(cx),
            cmd::SET_BACKGROUND => {
                if let Some(f) = targets.first().and_then(|r| model::abs(&self.home, r)) {
                    lite_core::wallpaper::choose(&f);
                    self.info(t("settings.appearance.background.updated").to_string());
                }
            }
            cmd::SHOW_IN_FOLDER => {
                if let Some(r) = targets.first().cloned() {
                    let dir = model::parent_of(&r);
                    self.navigate(cx, &dir);
                    self.select_only(&r);
                }
            }
            cmd::COPY | cmd::CUT => {
                let op = if id == cmd::COPY { ClipOp::Copy } else { ClipOp::Cut };
                self.clip = Some(ops::clip_of(&self.home, &targets, op));
                cx.mark_area(self.id, self.lay.body);
            }
            cmd::PASTE => self.paste(cx),
            cmd::RENAME => {
                if let Some(r) = targets.first().cloned() {
                    self.ask_rename(cx, &r);
                }
            }
            cmd::TRASH | cmd::DELETE => self.ask_delete(cx, targets),
            cmd::RESTORE => {
                let names = ops::trash_names(&targets);
                self.sel.clear();
                self.send(Job::Restore(names));
            }
            cmd::EXTRACT => {
                if let Some(r) = targets.first().cloned() {
                    self.info(t("plugin.files.archive.extracting").to_string());
                    self.send(Job::Extract(r));
                }
            }
            cmd::BOOKMARK => {
                let folder = match targets.first().and_then(|r| self.entry_by_rel(r)) {
                    Some(e) if e.dir => e.rel.clone(),
                    Some(_) => return,
                    None => self.cwd.clone(),
                };
                let on = !self.is_bookmarked(&folder);
                self.toggle_bookmark(&folder, on);
                self.relayout(cx);
            }
            cmd::PROPS => {
                let rel = match &what {
                    MenuFor::Entries(t) if !t.is_empty() => t[0].clone(),
                    _ => self.cwd.clone(),
                };
                self.open_props(cx, &rel);
            }
            cmd::NEW_FOLDER => {
                let p = Prompt::new(t("plugin.files.dialog.newFolderTitle").to_string(), t("plugin.files.dialog.newFolderDefault"), t("plugin.files.action.create"), t("plugin.files.action.cancel"));
                self.push_prompt(cx, p, PromptFor::NewFolder);
            }
            cmd::SELECT => {
                self.set_select_mode(cx, true);
                for r in targets {
                    self.sel.set.insert(r);
                }
            }
            cmd::DONE => self.set_select_mode(cx, false),
            cmd::SELECT_ALL => self.select_all(cx),
            cmd::HIDDEN => self.toggle_hidden(cx),
            cmd::EMPTY_TRASH => self.ask_confirm(cx, t("plugin.files.dialog.emptyTrash").to_string(), t("plugin.files.menu.emptyTrash"), ConfirmFor::EmptyTrash),
            cmd::VIEW_GRID => self.set_view(cx, ViewMode::Grid),
            cmd::VIEW_LIST => self.set_view(cx, ViewMode::List),
            cmd::TOGGLE_VIEW => self.set_view(cx, if self.view == ViewMode::Grid { ViewMode::List } else { ViewMode::Grid }),
            cmd::AUTOMOUNT => {
                let next = !self.automount;
                match lite_files_core::volumes::set_automount(next) {
                    Ok(()) => self.automount = next,
                    Err(e) => self.fail("plugin.files.toast.settingFailed", e),
                }
            }
            cmd::COPY_PATH => {
                let path = model::abs(&self.home, &self.target_dir()).map(|p| p.display().to_string()).unwrap_or_default();
                match &mut self.clipboard {
                    Some(c) => {
                        c.set(path);
                        self.info(t("plugin.files.toast.pathCopied").to_string());
                    }
                    None => self.error(t("plugin.files.toast.clipboardUnavailable").to_string()),
                }
            }
            cmd::SORT_NAME | cmd::SORT_SIZE | cmd::SORT_MODIFIED => {
                self.sort = [SortKey::Name, SortKey::Size, SortKey::Modified][(id - cmd::SORT_NAME) as usize];
                self.save_settings();
                self.reorder();
                self.relayout(cx);
            }
            cmd::SORT_ASC | cmd::SORT_DESC => {
                self.desc = id == cmd::SORT_DESC;
                self.save_settings();
                self.reorder();
                self.relayout(cx);
            }
            cmd::BM_OPEN => {
                if let MenuFor::Bookmark(p) = &what {
                    let p = p.clone();
                    self.navigate(cx, &p);
                }
            }
            cmd::BM_RENAME => {
                if let MenuFor::Bookmark(p) = what {
                    let name = self.bookmarks.iter().find(|(b, _, _)| *b == p).map(|(_, n, _)| n.clone()).unwrap_or_default();
                    let pr = Prompt::new(t("plugin.files.bookmark.renameTitle").to_string(), &name, t("plugin.files.action.save"), t("plugin.files.action.cancel"));
                    self.push_prompt(cx, pr, PromptFor::RenameBookmark(p));
                }
            }
            cmd::BM_REMOVE => {
                if let MenuFor::Bookmark(p) = what {
                    self.toggle_bookmark(&p, false);
                    self.relayout(cx);
                }
            }
            cmd::VOL_OPEN => {
                if let MenuFor::Volume(v) = what {
                    self.open_volume(cx, v);
                }
            }
            cmd::SHARE_LINK => {
                if let Some(r) = targets.first().cloned() {
                    self.open_share(cx, &r);
                }
            }
            cmd::SHARED_LINKS => self.open_shares(cx),
            cmd::SHARING => self.open_sharing(cx),
            cmd::VOL_EJECT => {
                if let MenuFor::Volume(v) = what {
                    self.eject(cx, v);
                }
            }
            _ if (cmd::FILTER..cmd::FILTER + 4).contains(&id) => self.set_filter(cx, TypeFilter::ALL[(id - cmd::FILTER) as usize]),
            _ if (cmd::COMPRESS..cmd::COMPRESS + 3).contains(&id) => {
                let (fmt, _) = FORMATS[(id - cmd::COMPRESS) as usize];
                let suggested = match targets.as_slice() {
                    [one] => model::split_ext(model::base_name(one)).0,
                    _ => t("plugin.files.archive.defaultName").to_string(),
                };
                let p = Prompt::new(t("plugin.files.archive.nameTitle").to_string(), &suggested, t("plugin.files.archive.compress"), t("plugin.files.action.cancel"));
                self.push_prompt(cx, p, PromptFor::Compress(targets, fmt));
            }
            _ if (cmd::PARENT..cmd::PARENT + 1000).contains(&id) => {
                if let Some((_, path)) = self.lay.crumb_items.get((id - cmd::PARENT) as usize).cloned() {
                    self.navigate(cx, &path);
                }
            }
            _ if (cmd::OPEN_WITH..cmd::OPEN_WITH + 1000).contains(&id) => {
                let app = self.menu_apps.get((id - cmd::OPEN_WITH) as usize).cloned();
                if let (Some(app), Some(r)) = (app, targets.first()) {
                    self.open_in(cx, r, &app);
                }
            }
            _ if (cmd::ALWAYS..=cmd::ALWAYS_AUTO).contains(&id) => {
                let app = self.menu_apps.get((id - cmd::ALWAYS) as usize).cloned();
                let Some(path) = targets.first().and_then(|r| model::abs(&self.home, r)) else { return };
                let names = lite_core::open::all_names([crate::open::mime_of(&path)]);
                match crate::open::choose(&names, app.as_ref().map(|a| a.id.as_str())) {
                    Ok(()) => {
                        if let Some(app) = app {
                            self.open_in(cx, &targets[0], &app);
                        }
                    }
                    Err(e) => self.error(e.to_string()),
                }
            }
            _ => {}
        }
        cx.mark(self.id);
    }

    // ---------- actions ----------

    pub fn set_view(&mut self, cx: &mut Cx<Self>, v: ViewMode) {
        if self.view != v {
            self.view = v;
            self.save_settings();
            self.layout();
            self.reorder();
        }
        self.relayout(cx);
    }

    pub fn set_filter(&mut self, cx: &mut Cx<Self>, f: TypeFilter) {
        self.filter = f;
        self.sel.clear();
        self.scroll.reset();
        self.reorder();
        self.relayout(cx);
    }

    pub fn toggle_hidden(&mut self, cx: &mut Cx<Self>) {
        self.hidden = !self.hidden;
        self.save_settings();
        self.reorder();
        self.relayout(cx);
    }

    pub fn set_select_mode(&mut self, cx: &mut Cx<Self>, on: bool) {
        self.select_mode = on;
        if !on {
            self.sel.clear();
        }
        self.relayout(cx);
    }

    pub fn select_all(&mut self, cx: &mut Cx<Self>) {
        let order: Vec<String> = self.order_rels().into_iter().map(str::to_string).collect();
        let refs: Vec<&str> = order.iter().map(String::as_str).collect();
        self.sel.all(&refs);
        cx.mark(self.id);
    }

    pub fn blur(&mut self, cx: &mut Cx<Self>) {
        if self.search.focused {
            self.search.focused = false;
            self.relayout(cx);
        }
    }

    /// Opens a file with `app`; with Files itself, in the preview.
    fn open_in(&mut self, cx: &mut Cx<Self>, rel: &str, app: &crate::open::DesktopApp) {
        if app.id == crate::open::FILES {
            if let Some(i) = self.entries.iter().position(|e| e.rel == rel) {
                self.open_look(cx, i);
            }
            return;
        }
        if let Some(p) = model::abs(&self.home, rel) {
            if !crate::open::open(&mut self.apps, &p, Some(app)) {
                self.error(t("plugin.files.toast.noApp").to_string());
            }
        }
    }

    /// Opens an entry: a folder in place, a file in its app (or the quick look).
    pub fn open_entry(&mut self, cx: &mut Cx<Self>, idx: usize) {
        let Some(e) = self.entries.get(idx).cloned() else { return };
        if e.dir {
            self.navigate(cx, &e.rel);
            return;
        }
        if model::is_trash(&e.rel) {
            return self.open_look(cx, idx);
        }
        let Some(path) = model::abs(&self.home, &e.rel) else { return };
        let mine = self.apps.for_mime(&crate::open::mime_of(&path)).first().is_some_and(|a| a.id == crate::open::FILES);
        if mine || !crate::open::open(&mut self.apps, &path, None) {
            self.open_look(cx, idx);
        }
    }

    pub fn open_volume(&mut self, cx: &mut Cx<Self>, v: usize) {
        let Some(vol) = self.volumes.get(v).cloned() else { return };
        if vol.mounted {
            self.navigate(cx, &model::volume_root(&vol.id));
        } else if !self.can_mount {
            self.error(t("plugin.files.volume.noUdisks").to_string());
        } else {
            self.send(Job::Mount(vol.id));
        }
    }

    pub fn eject(&mut self, cx: &mut Cx<Self>, v: usize) {
        let Some(vol) = self.volumes.get(v).cloned() else { return };
        if model::volume_id(&self.cwd) == Some(vol.id.as_str()) {
            self.navigate(cx, "");
        }
        self.send(Job::Eject(vol.id));
    }

    pub fn ask_rename(&mut self, cx: &mut Cx<Self>, rel: &str) {
        if model::is_trash(rel) {
            return;
        }
        let name = model::base_name(rel).to_string();
        let mut p = Prompt::new(t("plugin.files.dialog.renameTitle").to_string(), &name, t("plugin.files.action.rename"), t("plugin.files.action.cancel"));
        // The cursor goes before the extension, as in a file manager.
        let (stem, _) = model::split_ext(&name);
        let back = name.chars().count() - stem.chars().count();
        for _ in 0..back {
            p.field.key(Key { code: code::LEFT, ch: None, letter: None, ctrl: false, shift: false, alt: false });
        }
        self.push_prompt(cx, p, PromptFor::Rename(rel.to_string()));
    }

    pub fn ask_delete(&mut self, cx: &mut Cx<Self>, rels: Vec<String>) {
        if rels.is_empty() {
            return;
        }
        let permanent = ops::permanent(&rels);
        let msg = match rels.as_slice() {
            [one] => {
                let name = model::base_name(one).to_string();
                i18n::tf(if permanent { "plugin.files.dialog.deleteOne" } else { "plugin.files.dialog.trashOne" }, &[("name", &name)])
            }
            _ => i18n::tp(if permanent { "plugin.files.dialog.deleteMany" } else { "plugin.files.dialog.trashMany" }, rels.len() as i64, &[]),
        };
        let ok = if permanent { t("plugin.files.action.delete") } else { t("plugin.files.ctx.moveToTrash") };
        self.ask_confirm(cx, msg, ok, ConfirmFor::Delete(rels, permanent));
    }

    pub fn ask_confirm(&mut self, cx: &mut Cx<Self>, msg: String, ok: &str, what: ConfirmFor) {
        let mut c = Confirm::new(msg, ok, t("plugin.files.action.cancel"), true);
        c.layout(&self.text, self.w, self.h);
        self.close_menu();
        self.dialogs.push(Dialog::Confirm(c, what));
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn push_prompt(&mut self, cx: &mut Cx<Self>, mut p: Prompt, what: PromptFor) {
        p.layout(&self.text, self.w, self.h);
        self.close_menu();
        self.blur(cx);
        self.dialogs.push(Dialog::Prompt(p, what));
        self.fx.reset();
        cx.mark(self.id);
    }

    /// Paste into the folder on screen.
    pub fn paste(&mut self, cx: &mut Cx<Self>) {
        if self.cwd == RECENT || self.searching || model::is_trash(&self.cwd) {
            return;
        }
        let Some(clip) = self.clip.clone() else { return };
        let dest = self.cwd.clone();
        self.paste_clip(&clip, &dest);
        if clip.op == ClipOp::Cut {
            self.clip = None;
        }
        cx.mark(self.id);
    }

    fn paste_clip(&mut self, clip: &model::Clip, dest: &str) {
        let plan = ops::paste_plan(&self.home, clip, dest);
        if plan.is_empty() {
            return;
        }
        let moving = clip.op == ClipOp::Cut;
        self.info(t(if moving { "plugin.files.toast.moving" } else { "plugin.files.toast.copying" }).to_string());
        self.send(Job::Paste { plan, moving });
    }

    // ---------- dialogs ----------

    pub fn layout_dialogs(&mut self) {
        let (w, h) = (self.w, self.h);
        for d in &mut self.dialogs {
            match d {
                Dialog::Confirm(c, _) => c.layout(&self.text, w, h),
                Dialog::Prompt(p, _) => p.layout(&self.text, w, h),
                Dialog::Props(p) => view::place_props(&self.text, (w, h), p),
                // Placed with the preview, on the next turn.
                Dialog::Look(_) => {}
                Dialog::Share(d) => d.sheet_mut().layout(&self.text, (w, h)),
            }
        }
    }

    fn pop_dialog(&mut self, cx: &mut Cx<Self>) {
        if let Some(Dialog::Look(rel)) = self.dialogs.pop() {
            // The arrows moved the selection under it.
            self.reveal_rel(&rel);
        }
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn open_props(&mut self, cx: &mut Cx<Self>, rel: &str) {
        let e = match self.entry_by_rel(rel).cloned() {
            Some(e) => e,
            None => match model::abs(&self.home, rel).and_then(|p| Entry::read(&p, rel.to_string())) {
                Some(mut e) => {
                    if e.dir {
                        if let Some(p) = model::abs(&self.home, rel) {
                            e.count = Some(model::child_count(&p));
                        }
                    }
                    if rel.is_empty() {
                        e.name = self.home_label().to_string();
                    }
                    e
                }
                None => return,
            },
        };
        let path = model::abs(&self.home, rel);
        let default_app = if e.dir { None } else { path.as_ref().and_then(|p| self.apps.for_mime(&crate::open::mime_of(p)).into_iter().next()).map(|a| a.name) };
        let (rows, size_row) = ops::props_rows(&self.home, &e, default_app.as_deref());
        self.look_gen += 1;
        let gen = self.look_gen;
        if e.dir {
            if let Some(p) = path {
                self.send(Job::Size { path: p, gen });
            }
        }
        let mut p = Props { modal: lite_ui::overlay::Modal::place((self.w, self.h), false, 0.0), kv: Default::default(), rows, title: t("plugin.files.ctx.properties").to_string(), gen, size_row };
        view::place_props(&self.text, (self.w, self.h), &mut p);
        self.close_menu();
        self.dialogs.push(Dialog::Props(Box::new(p)));
        self.fx.reset();
        cx.mark(self.id);
    }

    // ---------- the preview ----------

    /// The quick look on an entry.
    pub fn open_look(&mut self, cx: &mut Cx<Self>, idx: usize) {
        let Some(rel) = self.entries.get(idx).map(|e| e.rel.clone()) else { return };
        self.sel.only(&rel);
        self.close_menu();
        if matches!(self.dialogs.last(), Some(Dialog::Look(_))) {
            self.dialogs.pop();
        } else {
            self.reveal_rel(&rel);
        }
        self.dialogs.push(Dialog::Look(rel));
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn mark_preview(&self, cx: &mut Cx<Self>) {
        if let Some(f) = self.preview.frame {
            cx.mark_area(self.id, f.card);
        }
    }

    fn toggle_panel(&mut self, cx: &mut Cx<Self>) {
        self.panel = !self.panel;
        self.save_settings();
        self.relayout(cx);
    }

    /// Every turn: the preview shows the quick look's entry, or the one
    /// selected when it is at the side, and goes on with what it does.
    pub fn preview_turn(&mut self, cx: &mut Cx<Self>) {
        let look = self.dialogs.iter().rev().find_map(|d| if let Dialog::Look(r) = d { Some(r.as_str()) } else { None });
        let (rel, frame) = match look {
            Some(r) => (Some(r), Some(look::over(self.w, self.h))),
            None if self.lay.panel.2 > 0.0 => {
                let one = if self.sel.len() == 1 { self.sel.set.iter().next().map(String::as_str) } else { None };
                (one, Some(look::Frame { card: self.lay.panel, how: lite_ui::preview::Place::Side, over: false }))
            }
            None => (None, None),
        };
        let p = &mut self.preview;
        if frame.is_none() && p.frame.is_none() {
            return;
        }
        let entry = rel.and_then(|r| self.entries.iter().find(|e| e.rel == r));
        if look.is_some() && entry.is_none() && self.loaded {
            // It went away.
            self.dialogs.retain(|d| !matches!(d, Dialog::Look(_)));
            cx.mark(self.id);
            return;
        }
        let scale = cx.win(self.id).map_or(1.0, |w| w.ui.scale());
        let was = p.frame;
        let mut dirty = p.set_frame(frame, &self.text);
        if frame.is_some() {
            dirty |= p.show(entry);
        }
        if p.scale != scale {
            p.scale = scale;
            dirty = true;
        }
        if dirty {
            p.layout(&self.text);
            for f in [was, frame].into_iter().flatten() {
                cx.mark_area(self.id, f.card);
            }
        }
        // The moving picture is over the window: what lies over it needs it away.
        let pic = p.picture_rect();
        let covered = self.menu.is_some()
            || matches!(self.drag, Drag::Move { .. })
            || !self.dialogs.is_empty() && !matches!(self.dialogs.last(), Some(Dialog::Look(_)))
            || self.toast.rect.is_some_and(|r| lite_ui::geom::overlaps(r, pic));
        if let Some(r) = p.tick(cx, self.id, covered) {
            cx.mark_area(self.id, r);
        }
    }

    /// The entry the preview shows.
    fn previewed(&self) -> Option<usize> {
        let rel = &self.preview.file.as_ref()?.rel;
        self.entries.iter().position(|e| e.rel == *rel)
    }

    /// The previous or next entry in the quick look.
    fn step_look(&mut self, _cx: &mut Cx<Self>, delta: isize) {
        let Some(Dialog::Look(rel)) = self.dialogs.last() else { return };
        let n = self.order.len();
        if n < 2 {
            return;
        }
        let k = self.order.iter().position(|&i| self.entries[i].rel == *rel).unwrap_or(0) as isize;
        let next = self.order[(k + delta).rem_euclid(n as isize) as usize];
        let rel = self.entries[next].rel.clone();
        // Only the card is painted again: the list is under the veil.
        self.sel.only(&rel);
        if let Some(Dialog::Look(r)) = self.dialogs.last_mut() {
            *r = rel;
        }
    }

    fn key_look(&mut self, cx: &mut Cx<Self>, k: Key) {
        let b = self.preview.parts.body;
        let (mx, my) = (b.0 + b.2 / 2.0, b.1 + b.3 / 2.0);
        let changed = match k.code {
            code::LEFT | code::UP => return self.step_look(cx, -1),
            code::RIGHT | code::DOWN => return self.step_look(cx, 1),
            code::ESC => return self.pop_dialog(cx),
            code::ENTER => return self.press_preview(cx, PHit::Open, 0.0, 0.0),
            code::PAGE_UP | code::PAGE_DOWN => {
                let dir = if k.code == code::PAGE_DOWN { 1.0 } else { -1.0 };
                if self.preview.pages().is_some() {
                    self.preview.page(dir as isize)
                } else {
                    self.preview.wheel(dir * b.3 * 0.85, mx, my, false)
                }
            }
            _ => match k.ch {
                Some(' ') => return self.pop_dialog(cx),
                Some('p' | 'P') => return self.press_preview(cx, PHit::Bar(Part::Play), 0.0, 0.0),
                Some('m' | 'M') => return self.press_preview(cx, PHit::Bar(Part::Mute), 0.0, 0.0),
                Some('+' | '=') => self.preview.zoom(-1.0, mx, my),
                Some('-') => self.preview.zoom(1.0, mx, my),
                Some('0') => self.preview.zoom_toggle(mx, my),
                _ => false,
            },
        };
        if changed {
            self.mark_preview(cx);
        }
    }

    pub fn press_preview(&mut self, cx: &mut Cx<Self>, h: PHit, x: f32, y: f32) {
        let id = self.id;
        match h {
            PHit::Prev => self.step_look(cx, -1),
            PHit::Next => self.step_look(cx, 1),
            PHit::Close => self.pop_dialog(cx),
            PHit::Expand => {
                if let Some(i) = self.previewed() {
                    self.open_look(cx, i);
                }
            }
            PHit::Open | PHit::OpenBig => {
                let Some(i) = self.previewed() else { return };
                let look = matches!(self.dialogs.last(), Some(Dialog::Look(_)));
                if look {
                    self.pop_dialog(cx);
                }
                // The app plays it now.
                self.preview.rest();
                self.open_entry(cx, i);
                if look && matches!(self.dialogs.last(), Some(Dialog::Look(_))) {
                    // It came back here: no app opens this.
                    self.error(t("plugin.files.toast.noApp").to_string());
                }
            }
            PHit::Extract => {
                let Some(i) = self.previewed() else { return };
                let rel = self.entries[i].rel.clone();
                if matches!(self.dialogs.last(), Some(Dialog::Look(_))) {
                    self.pop_dialog(cx);
                }
                self.info(t("plugin.files.archive.extracting").to_string());
                self.send(Job::Extract(rel));
            }
            PHit::PageUp | PHit::PageDown => _ = self.preview.page(if h == PHit::PageUp { -1 } else { 1 }),
            PHit::Up => _ = self.preview.enter(None, &self.text),
            PHit::Row(k) => _ = self.preview.enter(Some(k), &self.text),
            PHit::Bar(Part::Play) => self.preview.toggle(cx, id),
            PHit::Bar(Part::Mute) => {
                let (m, v) = (self.preview.muted, self.preview.volume);
                // A slider left at nothing comes back audible.
                self.preview.set_volume(cx, id, !m, if m && v <= 0.0 { 0.5 } else { v });
            }
            PHit::Bar(Part::Seek) | PHit::Wave => {
                let r = if h == PHit::Wave { self.preview.wave } else { self.preview.bar.seek };
                self.drag = Drag::Preview(PDrag::Seek(r));
                return self.preview_drag(cx, PDrag::Seek(r), x, y);
            }
            PHit::Bar(Part::Volume) => {
                self.drag = Drag::Preview(PDrag::Volume);
                return self.preview_drag(cx, PDrag::Volume, x, y);
            }
            PHit::Body => {
                let double = self.last_click.is_some_and(|(at, i)| i == usize::MAX && at.elapsed() < DOUBLE_CLICK);
                self.last_click = if double { None } else { Some((Instant::now(), usize::MAX)) };
                if !inside(self.preview.parts.body, x, y) {
                    return;
                }
                if let Some(url) = self.preview.link_at(x, y) {
                    lite_core::open::later(&url);
                } else if self.preview.kind == look::load::Kind::Video {
                    self.preview.toggle(cx, id);
                } else if double {
                    self.preview.zoom_toggle(x, y);
                } else if self.preview.can_pan() {
                    self.drag = Drag::Preview(PDrag::Pan(x, y));
                    return;
                } else {
                    return;
                }
            }
        }
        self.mark_preview(cx);
    }

    fn preview_drag(&mut self, cx: &mut Cx<Self>, d: PDrag, x: f32, y: f32) {
        let id = self.id;
        match d {
            PDrag::Seek(r) => {
                self.preview.drag_seek(cx, id, Some(transport::frac(r, x)));
                cx.mark_area(id, self.preview.parts.foot);
                cx.mark_area(id, self.preview.wave);
            }
            PDrag::Volume => {
                let v = self.preview.bar.volume;
                self.preview.set_volume(cx, id, false, transport::frac((v.0 + 8.0, v.1, v.2 - 16.0, v.3), x));
                cx.mark_area(id, self.preview.parts.foot);
            }
            PDrag::Pan(ox, oy) => {
                self.drag = Drag::Preview(PDrag::Pan(x, y));
                if self.preview.pan(x - ox, y - oy) {
                    cx.mark_area(id, self.preview.parts.body);
                }
            }
        }
    }

    fn press_dialog(&mut self, cx: &mut Cx<Self>, d: DHit, x: f32, y: f32) {
        match d {
            DHit::ConfirmCancel | DHit::PropsClose => self.pop_dialog(cx),
            DHit::ConfirmOk => self.confirmed(cx),
            DHit::PromptField | DHit::PromptCancel | DHit::PromptOk => {
                let ev = match self.dialogs.last_mut() {
                    Some(Dialog::Prompt(p, _)) => p.press(&self.text, x, y),
                    _ => DialogEvent::None,
                };
                self.prompt_event(cx, ev);
            }
        }
    }

    fn confirmed(&mut self, cx: &mut Cx<Self>) {
        let Some(Dialog::Confirm(_, what)) = self.dialogs.pop() else { return };
        match what {
            ConfirmFor::Delete(rels, permanent) => {
                let paths: Vec<_> = rels.iter().filter_map(|r| model::abs(&self.home, r)).collect();
                self.sel.clear();
                self.send(if permanent { Job::Delete(paths) } else { Job::Trash(paths) });
            }
            ConfirmFor::EmptyTrash => self.send(Job::EmptyTrash),
            ConfirmFor::Revoke(id) => self.share_revoke(cx, id),
        }
        self.fx.reset();
        cx.mark(self.id);
    }

    fn prompt_event(&mut self, cx: &mut Cx<Self>, ev: DialogEvent) {
        match ev {
            DialogEvent::Submit => {
                let Some(Dialog::Prompt(p, what)) = self.dialogs.pop() else { return };
                let v = p.value().trim().to_string();
                self.fx.reset();
                if !v.is_empty() {
                    self.prompt_done(cx, v, what);
                }
                cx.mark(self.id);
            }
            DialogEvent::Cancel => self.pop_dialog(cx),
            DialogEvent::Changed | DialogEvent::None => cx.mark(self.id),
        }
    }

    fn prompt_done(&mut self, cx: &mut Cx<Self>, v: String, what: PromptFor) {
        match what {
            PromptFor::NewFolder => match ops::mkdir(&self.home, &self.target_dir(), &v) {
                Ok(rel) => {
                    self.info(i18n::tf("plugin.files.toast.created", &[("name", &v)]));
                    self.reveal = vec![rel];
                    self.load(true);
                }
                Err(e) => self.op_error(e, "plugin.files.toast.createFailed"),
            },
            PromptFor::Rename(rel) => match ops::rename(&self.home, self.db.as_ref(), &rel, &v) {
                Ok(to) => {
                    self.info(i18n::tf("plugin.files.toast.renamed", &[("name", &v)]));
                    if let Some(th) = &mut self.thumbs {
                        th.forget(&rel);
                    }
                    self.reveal = vec![to];
                    self.load(true);
                    self.load_bookmarks();
                    crate::notify_widgets();
                }
                Err(e) => self.op_error(e, "plugin.files.toast.renameFailed"),
            },
            PromptFor::Compress(paths, fmt) => {
                self.info(t("plugin.files.archive.compressing").to_string());
                let to = self.target_dir();
                self.send(Job::Compress { paths, name: v, format: fmt.to_string(), to });
            }
            PromptFor::RenameBookmark(path) => {
                if let Some(db) = &self.db {
                    match bookmarks::add(db, USER, &path, &v) {
                        Ok(_) => self.load_bookmarks(),
                        Err(e) => self.fail("plugin.files.bookmark.failed", e),
                    }
                }
            }
        }
        self.relayout(cx);
    }

    fn op_error(&mut self, e: OpError, key: &'static str) {
        match e {
            OpError::Exists(name) => self.error(i18n::tf("plugin.files.toast.exists", &[("name", &name)])),
            OpError::Invalid => self.error(t(key).to_string()),
            OpError::Io(m) => self.fail(key, m),
        }
    }

    // ---------- the workers ----------

    pub fn jobs_done(&mut self, cx: &mut Cx<Self>) {
        for out in self.take_outputs() {
            self.job_out(cx, out);
        }
    }

    fn job_out(&mut self, cx: &mut Cx<Self>, out: Out) {
        match out {
            Out::Done { kind, ok, err, reveal, id } => {
                let n = ok as i64;
                let (good, bad): (Option<String>, &'static str) = match kind {
                    Kind::Paste => (Some(i18n::tp("plugin.files.toast.pasted", n, &[])), "plugin.files.toast.pasteFailed"),
                    Kind::Move => (Some(i18n::tp("plugin.files.toast.moved", n, &[])), "plugin.files.toast.pasteFailed"),
                    Kind::Trash => (Some(format!("{} · {}", t("plugin.files.notify.movedToTrash"), i18n::tp("plugin.files.notify.movedItems", n, &[]))), "plugin.files.toast.deleteFailed"),
                    Kind::Delete => (Some(i18n::tp("plugin.files.toast.deleted", n, &[])), "plugin.files.toast.deleteFailed"),
                    Kind::Restore => (Some(i18n::tp("plugin.files.toast.restored", n, &[])), "plugin.files.toast.restoreFailed"),
                    Kind::EmptyTrash => (Some(t("plugin.files.toast.trashEmptied").to_string()), "plugin.files.toast.emptyTrashFailed"),
                    Kind::Compress => (reveal.first().map(|r| i18n::tf("plugin.files.archive.created", &[("name", model::base_name(r))])), "plugin.files.archive.compressFailed"),
                    Kind::Extract => (reveal.first().map(|r| i18n::tf("plugin.files.archive.extracted", &[("name", model::base_name(r))])), "plugin.files.archive.extractFailed"),
                    Kind::Mount => (None, "plugin.files.volume.mountFailed"),
                    Kind::Eject => {
                        let label = self.volumes.iter().find(|v| v.id == id).map(|v| v.label.clone()).unwrap_or(id.clone());
                        (Some(i18n::tf("plugin.files.volume.ejected", &[("name", &label)])), "plugin.files.volume.ejectFailed")
                    }
                };
                match (&err, ok) {
                    (Some(e), 0) => self.fail(bad, e),
                    (Some(e), _) => {
                        eprintln!("{}: {}: {e}", crate::APP, t(bad));
                        if let Some(g) = good {
                            self.info(g);
                        }
                    }
                    (None, _) => {
                        if let Some(g) = good {
                            self.info(g);
                        }
                    }
                }
                match kind {
                    Kind::Mount => {
                        lite_files_core::volumes::invalidate();
                        self.send(Job::Volumes);
                        if ok > 0 {
                            self.navigate(cx, &model::volume_root(&id));
                        }
                    }
                    Kind::Eject => {
                        lite_files_core::volumes::invalidate();
                        self.send(Job::Volumes);
                    }
                    _ => {
                        // Copies, archives and restores show selected where they landed.
                        let here: Vec<String> = reveal.into_iter().filter(|r| model::parent_of(r) == self.cwd).collect();
                        if !here.is_empty() {
                            self.reveal = here;
                        }
                        self.load(true);
                        crate::notify_widgets();
                    }
                }
                self.relayout(cx);
            }
            Out::Search { gen, found } => {
                if gen == self.search_gen && self.searching {
                    self.entries = found.iter().filter_map(|v| Entry::from_json(&self.home, v)).collect();
                    self.loaded = true;
                    self.gen += 1;
                    self.after_listing();
                    self.relayout(cx);
                }
            }
            Out::Recent { gen, found } => {
                if gen == self.gen && self.cwd == RECENT && !self.searching {
                    self.entries = found.iter().filter_map(|v| Entry::from_json(&self.home, v)).collect();
                    self.loaded = true;
                    self.after_listing();
                    self.relayout(cx);
                }
            }
            Out::Volumes(list) => self.apply_volumes(cx, list),
            Out::Size { gen, bytes, files, dirs } => {
                if let Some(Dialog::Props(p)) = self.dialogs.last_mut() {
                    if p.gen == gen {
                        if let Some(i) = p.size_row {
                            p.rows[i].1 = format!("{} ({})", model::format_size(bytes), i18n::tp("plugin.files.status.items", (files + dirs) as i64, &[]));
                        }
                        view::place_props(&self.text, (self.w, self.h), p);
                        cx.mark(self.id);
                    }
                }
            }
        }
    }

    pub fn thumbs_ready(&mut self, cx: &mut Cx<Self>) {
        let Some(th) = &mut self.thumbs else { return };
        let index: std::collections::HashMap<&str, i64> = self.entries.iter().map(|e| (e.rel.as_str(), e.modified)).collect();
        let (dims, thumbs) = th.take(|rel| index.get(rel).copied());
        if !dims.is_empty() {
            let map: std::collections::HashMap<String, (u32, u32)> = dims.into_iter().map(|(r, w, h)| (r, (w, h))).collect();
            for e in &mut self.entries {
                if let Some(&d) = map.get(&e.rel) {
                    e.dims = Some(d);
                }
            }
            if self.view == ViewMode::Grid {
                self.gallery_key = (u64::MAX, 0);
                self.layout_content();
                cx.mark_area(self.id, self.lay.body);
            }
        }
        if thumbs {
            cx.mark_area(self.id, self.lay.body);
            if !self.preview.film_shows() {
                self.mark_preview(cx);
            }
        }
    }

    // ---------- search ----------

    pub fn run_search(&mut self, cx: &mut Cx<Self>) {
        let q = self.search.text().trim().to_string();
        if q.chars().count() < 2 {
            if q.is_empty() && self.searching {
                self.exit_search(cx);
            }
            return;
        }
        self.searching = true;
        self.search_gen += 1;
        let gen = self.search_gen;
        self.sel.clear();
        self.scroll.reset();
        self.send(Job::Search { query: q, gen });
        self.relayout(cx);
    }

    pub fn exit_search(&mut self, cx: &mut Cx<Self>) {
        self.search_due = None;
        if self.searching {
            self.searching = false;
            self.load(false);
        }
        self.relayout(cx);
    }

    // ---------- keys ----------

    pub fn on_key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if k.ctrl && k.letter == Some('v') && (self.search.focused || matches!(self.dialogs.last(), Some(Dialog::Prompt(..) | Dialog::Share(_)))) {
            if let Some(s) = self.clipboard.as_mut().and_then(|c| c.request()) {
                self.paste_text(cx, &s);
            }
            return;
        }
        if let Some(d) = self.dialogs.last_mut() {
            match d {
                Dialog::Confirm(..) => match k.code {
                    code::ESC => self.pop_dialog(cx),
                    code::ENTER => self.confirmed(cx),
                    _ => {}
                },
                Dialog::Prompt(p, _) => {
                    let ev = p.key(k);
                    self.prompt_event(cx, ev);
                }
                Dialog::Props(_) => {
                    if matches!(k.code, code::ESC | code::ENTER) {
                        self.pop_dialog(cx);
                    }
                }
                Dialog::Share(_) => self.share_key(cx, k),
                Dialog::Look(_) => self.key_look(cx, k),
            }
            return;
        }
        if self.menu.is_some() {
            if k.code == code::ESC {
                self.mark_menu(cx);
                self.close_menu();
            }
            return;
        }
        if self.search.focused {
            return self.key_search(cx, k);
        }
        if k.ctrl && !k.alt {
            match k.letter {
                Some('1') => return self.set_view(cx, ViewMode::List),
                Some('2') => return self.set_view(cx, ViewMode::Grid),
                Some('f') | Some('l') => {
                    self.search.focused = true;
                    return self.relayout(cx);
                }
                Some('h') => return self.toggle_hidden(cx),
                Some('d') => {
                    let t = self.targets();
                    let folder = match t.first().and_then(|r| self.entry_by_rel(r)) {
                        Some(e) if e.dir => e.rel.clone(),
                        _ => self.cwd.clone(),
                    };
                    if folder != RECENT && !model::is_trash(&folder) {
                        let on = !self.is_bookmarked(&folder);
                        self.toggle_bookmark(&folder, on);
                        self.relayout(cx);
                    }
                    return;
                }
                Some('n') if k.shift => return self.command(cx, cmd::NEW_FOLDER, MenuFor::App),
                Some('a') => return self.select_all(cx),
                Some('c') | Some('x') => {
                    let t = self.targets();
                    if !t.is_empty() && !model::is_trash(&self.cwd) {
                        let id = if k.letter == Some('c') { cmd::COPY } else { cmd::CUT };
                        self.command(cx, id, MenuFor::Entries(t));
                    }
                    return;
                }
                Some('v') => return self.paste(cx),
                Some('r') => {
                    self.load(true);
                    return self.relayout(cx);
                }
                _ => {}
            }
        }
        if k.alt {
            match k.code {
                code::LEFT => return self.go_back(cx),
                code::RIGHT => return self.go_forward(cx),
                code::UP => return self.go_up(cx),
                _ => {}
            }
        }
        let trashed = model::is_trash(&self.cwd);
        match k.code {
            code::ESC => {
                if self.select_mode {
                    self.set_select_mode(cx, false);
                } else if self.searching {
                    self.search.set("");
                    self.exit_search(cx);
                } else if self.panes.is_stacked() && self.panes.top() == Pane::Folder {
                    self.panes.back();
                    self.relayout(cx);
                } else if !self.sel.is_empty() {
                    self.sel.clear();
                    cx.mark(self.id);
                }
            }
            code::ENTER => {
                if let Some(i) = self.targets().first().and_then(|r| self.entries.iter().position(|e| e.rel == *r)) {
                    self.open_entry(cx, i);
                }
            }
            code::F2 if !trashed => {
                if let Some(r) = self.targets().first().cloned() {
                    self.ask_rename(cx, &r);
                }
            }
            code::DELETE | code::BACKSPACE => {
                let t = self.targets();
                self.ask_delete(cx, t);
            }
            code::UP | code::DOWN | code::LEFT | code::RIGHT | code::HOME | code::END => self.key_move(cx, k),
            code::PAGE_UP | code::PAGE_DOWN => {
                let dy = self.lay.body.3 * 0.85 * if k.code == code::PAGE_DOWN { 1.0 } else { -1.0 };
                if self.scroll.by(dy) {
                    cx.mark_area(self.id, self.lay.body);
                }
            }
            _ if k.ch == Some(' ') => {
                if let Some(i) = self.targets().first().and_then(|r| self.entries.iter().position(|e| e.rel == *r)) {
                    self.open_look(cx, i);
                }
            }
            _ => {
                // Letters jump to the next name starting with them.
                if let Some(c) = k.text().filter(|c| !c.is_control() && !k.alt) {
                    let (ref mut buf, ref mut at) = self.typeahead;
                    if at.elapsed() > std::time::Duration::from_millis(900) {
                        buf.clear();
                    }
                    buf.push(c);
                    *at = Instant::now();
                    let prefix = buf.clone();
                    let cur = self.sel.anchor.as_ref().and_then(|a| self.order.iter().position(|&i| self.entries[i].rel == *a)).unwrap_or(0);
                    let from = if prefix.chars().count() == 1 { cur + 1 } else { cur };
                    if let Some(k) = model::type_ahead(&self.entries, &self.order, from, &prefix) {
                        let rel = self.entries[self.order[k]].rel.clone();
                        self.select_only(&rel);
                        cx.mark(self.id);
                    }
                }
            }
        }
    }

    /// The arrows: the list moves by rows (Left goes up, Right opens a folder,
    /// as in LiteAura); the gallery moves left, right, and by rows on screen.
    fn key_move(&mut self, cx: &mut Cx<Self>, k: Key) {
        let order: Vec<String> = self.order_rels().into_iter().map(str::to_string).collect();
        if order.is_empty() {
            return;
        }
        let refs: Vec<&str> = order.iter().map(String::as_str).collect();
        let delta: isize = match (self.view, k.code) {
            (_, code::HOME) => -(order.len() as isize),
            (_, code::END) => order.len() as isize,
            (ViewMode::List, code::UP) => -1,
            (ViewMode::List, code::DOWN) => 1,
            (ViewMode::List, code::LEFT) => return self.go_up(cx),
            (ViewMode::List, code::RIGHT) => {
                if let Some(i) = self.targets().first().and_then(|r| self.entries.iter().position(|e| e.rel == *r && e.dir)) {
                    self.open_entry(cx, i);
                }
                return;
            }
            (ViewMode::Grid, code::LEFT) => -1,
            (ViewMode::Grid, code::RIGHT) => 1,
            (ViewMode::Grid, _) => {
                // The nearest item in the row above or below.
                let cur = self.sel.anchor.as_ref().and_then(|a| self.gallery.cells.iter().position(|c| self.entries[c.idx].rel == *a));
                let Some(ci) = cur else {
                    self.sel.step(&refs, 1, false);
                    return self.after_move(cx);
                };
                let c = self.gallery.cells[ci];
                let down = k.code == code::DOWN;
                let mid = c.x + c.w / 2.0;
                let best = self
                    .gallery
                    .cells
                    .iter()
                    .filter(|o| if down { o.y > c.y + 1.0 } else { o.y < c.y - 1.0 })
                    .min_by(|a, b| {
                        let da = (a.y - c.y).abs() * 4.0 + (a.x + a.w / 2.0 - mid).abs();
                        let db = (b.y - c.y).abs() * 4.0 + (b.x + b.w / 2.0 - mid).abs();
                        da.total_cmp(&db)
                    })
                    .map(|o| self.entries[o.idx].rel.clone());
                if let Some(r) = best {
                    if k.shift {
                        self.sel.set.insert(r.clone());
                        self.sel.anchor = Some(r.clone());
                    } else {
                        self.sel.only(&r);
                    }
                    self.reveal_rel(&r);
                }
                return self.after_move(cx);
            }
            _ => 0,
        };
        self.sel.step(&refs, delta, k.shift);
        self.after_move(cx);
    }

    fn after_move(&mut self, cx: &mut Cx<Self>) {
        if let Some(a) = self.sel.anchor.clone() {
            self.reveal_rel(&a);
        }
        cx.mark_area(self.id, self.lay.body);
        cx.mark_area(self.id, self.lay.status);
    }

    fn key_search(&mut self, cx: &mut Cx<Self>, k: Key) {
        match k.code {
            code::ESC => {
                if self.search.is_empty() {
                    self.blur(cx);
                } else {
                    self.search.set("");
                    self.exit_search(cx);
                }
            }
            code::DOWN => {
                self.blur(cx);
                let refs: Vec<String> = self.order_rels().into_iter().map(str::to_string).collect();
                let refs: Vec<&str> = refs.iter().map(String::as_str).collect();
                self.sel.step(&refs, 1, false);
                cx.mark(self.id);
            }
            _ => match self.search.key(k) {
                FieldEvent::Changed => {
                    self.search_due = Some(Instant::now() + SEARCH_DELAY);
                    cx.mark_area(self.id, inflate(self.lay.search, 2.0));
                }
                FieldEvent::Submit => {
                    self.search_due = None;
                    self.run_search(cx);
                }
                FieldEvent::Moved => cx.mark_area(self.id, inflate(self.lay.search, 2.0)),
                FieldEvent::Ignored => {}
            },
        }
    }

    pub fn paste_text(&mut self, cx: &mut Cx<Self>, s: &str) {
        let line: String = s.replace(['\n', '\r'], " ");
        if self.share_paste(cx, &line) {
            return;
        }
        if let Some(Dialog::Prompt(p, _)) = self.dialogs.last_mut() {
            p.field.insert(&line);
            cx.mark(self.id);
        } else if self.search.focused {
            self.search.insert(&line);
            self.search_due = Some(Instant::now() + SEARCH_DELAY);
            cx.mark_area(self.id, inflate(self.lay.search, 2.0));
        }
    }

    // ---------- test hooks ----------

    /// `debug …` messages, for the screenshot tests: `go <path>`, `view
    /// list|grid`, `select <name>[,<name>…]`, `menu [app|path|view]`,
    /// `props`, `look`, `rename`, `delete`, `newfolder`, `filter <i>`,
    /// `places open|rail`, `pane places|folder`, `search <text>`, `cut`,
    /// `panel on|off`, `preview play|mute|page|zoom|state` (the last on
    /// stderr), `hover <name>`, `scroll <dy>`, `paste`, `type <text>` (into the prompt,
    /// submitted), `confirm`, `close`.
    pub fn debug(&mut self, cx: &mut Cx<Self>, d: &str) {
        let (verb, arg) = d.split_once(' ').unwrap_or((d, ""));
        let (cx_, cy_) = (self.w / 2.0, self.h / 2.0);
        match verb {
            "go" => {
                let rel = arg.to_string();
                self.navigate(cx, &rel);
            }
            "view" => self.set_view(cx, if arg == "list" { ViewMode::List } else { ViewMode::Grid }),
            "select" => {
                self.sel.clear();
                for name in arg.split(',') {
                    if let Some(e) = self.entries.iter().find(|e| e.name == name.trim()) {
                        let r = e.rel.clone();
                        self.sel.set.insert(r.clone());
                        self.sel.anchor = Some(r);
                    }
                }
                if let Some(a) = self.sel.anchor.clone() {
                    self.reveal_rel(&a);
                }
                cx.mark(self.id);
            }
            "menu" => {
                let (x, y) = self.anchor_of_selection().unwrap_or((cx_, cy_));
                match arg {
                    "app" => self.press(cx, Hit::More, x, y, BTN_LEFT),
                    "view" => self.press(cx, Hit::ViewMenu, x, y, BTN_LEFT),
                    "path" => self.press(cx, Hit::PathMenu, x, y, BTN_LEFT),
                    _ => {
                        let t = self.targets();
                        let entries = self.entry_entries(&t);
                        self.open_menu(cx, entries, MenuFor::Entries(t), None, x, y);
                    }
                }
                cx.mark(self.id);
            }
            "props" => {
                let rel = self.targets().first().cloned().unwrap_or_else(|| self.cwd.clone());
                self.open_props(cx, &rel);
            }
            "look" => {
                if let Some(i) = self.targets().first().and_then(|r| self.entries.iter().position(|e| e.rel == *r)) {
                    self.open_look(cx, i);
                }
            }
            "panel" => {
                if self.panel != (arg == "on") {
                    self.toggle_panel(cx);
                }
            }
            "preview" => {
                let b = self.preview.parts.body;
                match arg {
                    "play" => self.press_preview(cx, PHit::Bar(Part::Play), 0.0, 0.0),
                    "mute" => self.press_preview(cx, PHit::Bar(Part::Mute), 0.0, 0.0),
                    "page" => self.press_preview(cx, PHit::PageDown, 0.0, 0.0),
                    "zoom" => _ = self.preview.zoom_toggle(b.0 + b.2 / 2.0, b.1 + b.3 / 2.0),
                    _ => eprintln!("{}: preview {}", crate::APP, self.preview.state()),
                }
                self.mark_preview(cx);
            }
            "rename" => {
                if let Some(r) = self.targets().first().cloned() {
                    self.ask_rename(cx, &r);
                }
            }
            "delete" => {
                let t = self.targets();
                self.ask_delete(cx, t);
            }
            "newfolder" => self.command(cx, cmd::NEW_FOLDER, MenuFor::App),
            "filter" => {
                let i: usize = arg.parse().unwrap_or(0);
                self.set_filter(cx, TypeFilter::ALL[i.min(3)]);
            }
            "places" => {
                self.places_open = arg == "open";
                self.relayout(cx);
            }
            "pane" => {
                if arg == "places" {
                    self.panes.back();
                } else {
                    self.panes.show(Pane::Folder);
                }
                self.panes.settle();
                self.relayout(cx);
            }
            "search" => {
                self.search.set(arg);
                self.run_search(cx);
            }
            "cut" => {
                let t = self.targets();
                self.command(cx, cmd::CUT, MenuFor::Entries(t));
            }
            "hover" => {
                if let Some(i) = self.entries.iter().position(|e| e.name == arg) {
                    self.fx.hover(Some(Hit::Entry(i as u32)));
                    self.fx.reset();
                    self.fx.hover(Some(Hit::Entry(i as u32)));
                    cx.mark(self.id);
                }
            }
            "paste" => self.paste(cx),
            "type" => {
                // Types into the open prompt and submits it.
                if let Some(Dialog::Prompt(p, _)) = self.dialogs.last_mut() {
                    p.field.set(arg);
                }
                self.prompt_event(cx, DialogEvent::Submit);
            }
            "confirm" => {
                if matches!(self.dialogs.last(), Some(Dialog::Confirm(..))) {
                    self.confirmed(cx);
                }
            }
            "scroll" => {
                if self.scroll.by(arg.parse().unwrap_or(0.0)) {
                    cx.mark_area(self.id, self.lay.body);
                }
            }
            "share" => {
                if let Some(r) = self.entries.iter().find(|e| e.name == arg).map(|e| e.rel.clone()) {
                    self.open_share(cx, &r);
                }
            }
            "shares" => self.open_shares(cx),
            "sharing" => self.open_sharing(cx),
            "sharefield" => {
                // `sharefield <index> <text>`: types into a field of the top share dialog.
                let (i, v) = arg.split_once(' ').unwrap_or((arg, ""));
                if let Some(Dialog::Share(d)) = self.dialogs.last_mut() {
                    if let Some(f) = d.sheet_mut().fields.get_mut(i.parse::<usize>().unwrap_or(99)) {
                        f.set(v);
                    }
                }
                cx.mark(self.id);
            }
            "shareseg" => {
                if let Some(Dialog::Share(d)) = self.dialogs.last_mut() {
                    d.sheet_mut().seg = arg.parse().unwrap_or(0);
                }
                cx.mark(self.id);
            }
            "sharepress" => {
                // `sharepress btn <id>|toggle <i>|choice <i>|field <i>|copy <i>|revoke <i>`
                let (what, i) = arg.split_once(' ').unwrap_or((arg, "0"));
                let i: u16 = i.parse().unwrap_or(0);
                use crate::share_ui::SHit;
                let h = match what {
                    "btn" => SHit::Btn(i as u8),
                    "toggle" => SHit::Toggle(i as u8),
                    "choice" => SHit::Choice(i as u8),
                    "field" => SHit::Field(i as u8),
                    "copy" => SHit::RowCopy(i),
                    "revoke" => SHit::RowRevoke(i),
                    _ => SHit::Close,
                };
                self.share_press(cx, h, 0.0);
            }
            "close" => {
                self.dialogs.clear();
                self.close_menu();
                cx.mark(self.id);
            }
            _ => {}
        }
    }

    /// The middle of the first selected entry on screen.
    fn anchor_of_selection(&self) -> Option<(f32, f32)> {
        let a = self.sel.anchor.as_ref()?;
        let b = self.lay.body;
        let off = self.scroll.offset();
        match self.view {
            ViewMode::List => {
                let k = self.order.iter().position(|&i| self.entries[i].rel == *a)?;
                Some((b.0 + 120.0, b.1 + 4.0 + k as f32 * ROW - off + ROW / 2.0))
            }
            ViewMode::Grid => {
                let c = self.gallery.cells.iter().find(|c| self.entries[c.idx].rel == *a)?;
                Some((c.x + c.w / 2.0, c.y + b.1 - off + c.h / 2.0))
            }
        }
    }
}

/// An archive's entries directly inside `dir`, folders first (LiteAura's
/// `archiveChildren`): (name, folder, size).
pub fn archive_rows(v: &serde_json::Value, dir: &str) -> Vec<(String, bool, u64)> {
    let prefix = if dir.is_empty() { String::new() } else { format!("{dir}/") };
    let mut out: Vec<(String, bool, u64)> = Vec::new();
    let mut seen = HashSet::new();
    for e in v["entries"].as_array().into_iter().flatten() {
        let path = e["path"].as_str().unwrap_or("").trim_end_matches('/');
        let Some(rest) = path.strip_prefix(&prefix) else { continue };
        if rest.is_empty() {
            continue;
        }
        // A deeper entry still names the folder it is in (archives may list no folder rows).
        let (name, deeper) = match rest.split_once('/') {
            Some((first, _)) => (first, true),
            None => (rest, false),
        };
        let is_dir = deeper || e["dir"].as_bool().unwrap_or(false);
        if seen.insert(name.to_string()) {
            out.push((name.to_string(), is_dir, if is_dir { 0 } else { e["size"].as_u64().unwrap_or(0) }));
        } else if is_dir {
            if let Some(r) = out.iter_mut().find(|r| r.0 == name) {
                r.1 = true;
            }
        }
    }
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| model::natural_cmp(&model::fold(&a.0), &model::fold(&b.0))));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_listing_by_folder() {
        let v = serde_json::json!({"entries": [
            {"path": "b.txt", "size": 3, "dir": false},
            {"path": "Sub/", "size": 0, "dir": true},
            {"path": "Sub/c.txt", "size": 5, "dir": false},
            {"path": "Deep/x/y.txt", "size": 1, "dir": false},
        ]});
        let top = archive_rows(&v, "");
        assert_eq!(top, vec![("Deep".into(), true, 0), ("Sub".into(), true, 0), ("b.txt".into(), false, 3)]);
        assert_eq!(archive_rows(&v, "Sub"), vec![("c.txt".into(), false, 5)]);
        assert_eq!(archive_rows(&v, "Deep"), vec![("x".into(), true, 0)]);
    }
}
