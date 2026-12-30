//! The viewer (LiteAura's `photos-viewer`): one photo over a near-black
//! backdrop, fitted, zoomed around the pointer by the wheel, `+` and `-`,
//! dragged when zoomed, a double click toggling fit and actual size; the
//! previous and next arrows at the sides; a top bar with the date, the
//! position and place, and the actions (favourite, info, slideshow, rotate,
//! edit, share, more, trash). The info panel lists the EXIF data. A
//! slideshow moves on every 4.5 s (a video waits its length, 30 s at most).
//!
//! The photo is decoded for the box it fills (`thumbs::Thumbs::want_full`),
//! a finer one once a zoom settles; the neighbours are decoded ahead. The
//! grid's thumbnail stands in while the decode runs.
//!
//! A picture opened by its path (Files, another program) that the library does
//! not have is shown "loose": its folder is what the arrows walk, and the
//! actions that need the library are not there.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_photos_core::store::{self, Item, Row};
use lite_photos_core::thumbs::Source;
use lite_ui::app::{Cx, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::button::IconButton;
use lite_ui::canvas::fill_rect;
use lite_ui::compact::{Action, Toolbar};
use lite_ui::data::KeyValue;
use lite_ui::geom::inside;
use lite_ui::imageview::{paint_scaled, ImageView, Quality};
use lite_ui::menu::{ContextMenu, Entry, Item as MenuItem};
use lite_ui::{icon, keys::code, rgba, theme, Canvas, Key, Text, Weight, R};

use crate::{model, Act, BarId, Hit, MenuFor, Photos, USER};

const SLIDE: Duration = Duration::from_millis(4500);
const BAR_H: f32 = lite_ui::top::H;
const INFO_W: f32 = 300.0;
const INFO_PAD: f32 = 20.0;
/// A zoom settles this long before the finer decode is asked for.
pub const SETTLE: Duration = Duration::from_millis(250);
/// The finest decode asked for (pixels): about 36 MB of pixmap.
pub const MAX_DECODE: f32 = 9_000_000.0;

#[derive(Default, Debug, Clone, Copy)]
pub struct VLay {
    pub bar: R,
    pub back: R,
    pub stage: R,
    pub prev: R,
    pub next: R,
    pub info: R,
    pub info_close: R,
    pub play: R,
    pub compact: bool,
}

pub struct Viewer {
    pub index: usize,
    pub id: i64,
    pub ts: i64,
    pub video: bool,
    pub total: usize,
    pub item: Option<Item>,
    pub src: Option<Source>,
    pub albums: Vec<String>,
    /// The pictures of the folder a file outside the library is in; empty for
    /// the library's own.
    pub loose: Vec<PathBuf>,
    pub iv: ImageView,
    pub info: bool,
    pub slideshow: bool,
    pub next_at: Option<Instant>,
    pub drag: Option<(f32, f32)>,
    pub dragged: bool,
    pub last_click: Option<Instant>,
    pub settle_at: Option<Instant>,
    /// The box decoded at fit (the stage).
    pub fine: Option<(u32, u32)>,
    pub bar: Toolbar<Act>,
    pub lay: VLay,
    pub kv: KeyValue,
}

impl Viewer {
    pub fn new(index: usize) -> Viewer {
        let mut bar = Toolbar::new(lite_ui::compact::Align::End);
        bar.gap = 4.0;
        Viewer {
            index,
            id: 0,
            ts: 0,
            video: false,
            total: 0,
            item: None,
            src: None,
            albums: Vec::new(),
            loose: Vec::new(),
            iv: ImageView::default(),
            info: false,
            slideshow: false,
            next_at: None,
            drag: None,
            dragged: false,
            last_click: None,
            settle_at: None,
            fine: None,
            bar,
            lay: VLay::default(),
            kv: KeyValue::default(),
        }
    }

    /// Shows the photo at `index` of `rows`.
    pub fn show(&mut self, db: &Db, home: &std::path::Path, rows: &[Row], index: usize) {
        if let Some(p) = self.loose.get(index) {
            let it = store::loose(p);
            self.id = it.as_ref().map_or(-1, |i| i.id);
            self.total = self.loose.len();
            self.ts = it.as_ref().and_then(|i| lite_photos_core::meta::wall_ts(&i.taken_at)).unwrap_or(0);
            self.video = it.as_ref().is_some_and(Item::is_video);
            self.src = it.as_ref().map(|i| store::loose_source(home, i));
            self.item = it;
        } else {
            let Some(r) = rows.get(index) else { return };
            self.total = rows.len();
            self.id = r.id;
            self.ts = r.taken_ts;
            self.video = r.video;
            self.item = store::item(db, USER, r.id).ok().flatten();
            self.src = store::source(db, USER, home, r.id);
            self.albums = store::item_albums(db, USER, r.id).unwrap_or_default().iter().filter_map(|a| a["name"].as_str().map(str::to_string)).collect();
        }
        self.index = index;
        let (w, h) = self.item.as_ref().map(|i| i.shown_size()).unwrap_or((1, 1));
        self.iv.set_source(w.max(1) as u32, h.max(1) as u32);
        self.iv.reset();
        self.fine = None;
        self.settle_at = None;
        self.drag = None;
        if self.slideshow {
            self.schedule();
        }
    }

    pub fn version(&self) -> i64 {
        self.src.as_ref().map(|s| s.mtime * 4 + s.rotation.rem_euclid(360) / 90).unwrap_or(0)
    }

    pub fn start_slideshow(&mut self) {
        self.slideshow = true;
        self.schedule();
    }

    pub fn stop_slideshow(&mut self) {
        self.slideshow = false;
        self.next_at = None;
    }

    fn schedule(&mut self) {
        let wait = if self.video {
            let secs = self.item.as_ref().map(|i| i.duration_ms / 1000).filter(|s| *s > 0).unwrap_or(10).min(30);
            Duration::from_millis(secs as u64 * 1000 + 800)
        } else {
            SLIDE
        };
        self.next_at = Some(Instant::now() + wait);
    }

    pub fn animating(&self) -> bool {
        self.settle_at.is_some()
    }

    pub fn trashed(&self) -> bool {
        self.item.as_ref().is_some_and(|i| i.trashed_at.is_some())
    }

    pub fn actions(&self) -> Vec<Action<'static, Act>> {
        let ic = |a: Act| Action::named(a, a.icon(), a.label());
        let loaded = self.item.is_some();
        if self.trashed() {
            return vec![ic(Act::Restore), ic(Act::DeleteForever).kind(lite_ui::button::ButtonKind::Danger)];
        }
        if !self.loose.is_empty() {
            return vec![ic(Act::Info).active(self.info), ic(if self.slideshow { Act::StopSlideshow } else { Act::Slideshow }).active(self.slideshow)];
        }
        let fav = self.item.as_ref().is_some_and(|i| i.favorite);
        let mut v = vec![
            ic(if fav { Act::Unfavorite } else { Act::Favorite }).active(fav).disabled(!loaded),
            ic(Act::Info).active(self.info),
            ic(if self.slideshow { Act::StopSlideshow } else { Act::Slideshow }).active(self.slideshow),
        ];
        if !self.video {
            v.push(ic(Act::RotateLeft).disabled(!loaded));
            v.push(ic(Act::RotateRight).disabled(!loaded));
            let editable = self.item.as_ref().is_some_and(|i| lite_photos_core::media::is_decodable(&i.ext));
            if editable {
                v.push(ic(Act::Edit));
            }
        }
        v.push(ic(Act::Share).disabled(!loaded));
        v.push(ic(Act::More).disabled(!loaded));
        v.push(ic(Act::Trash).kind(lite_ui::button::ButtonKind::Danger).disabled(!loaded));
        v
    }

    pub fn layout(&mut self, text: &Text, w: f32, h: f32) {
        let compact = lite_ui::compact::is_compact(w);
        let bar = (0.0, 0.0, w, BAR_H);
        // After the window controls (lite-ui's chrome).
        let back = (lite_ui::chrome::inset(w), 10.0, 34.0, 34.0);
        let info_w = if self.info && !compact { lite_ui::parts::details_w(w).unwrap_or(INFO_W.min(w * 0.45)) } else { 0.0 };
        let stage = (0.0, BAR_H, w - info_w, (h - BAR_H).max(1.0));
        let info = if self.info {
            if compact {
                (0.0, BAR_H + stage.3 * 0.35, w, stage.3 * 0.65)
            } else {
                (w - info_w, BAR_H, info_w, stage.3)
            }
        } else {
            (0.0, 0.0, 0.0, 0.0)
        };
        let side = lite_ui::button::ROUND;
        let cy = stage.1 + stage.3 / 2.0 - side / 2.0;
        self.lay = VLay {
            bar,
            back,
            stage,
            prev: (stage.0 + 10.0, cy, side, side),
            next: (stage.0 + stage.2 - 10.0 - side, cy, side, side),
            info,
            info_close: (info.0 + info.2 - 46.0, info.1 + 12.0, 34.0, 34.0),
            play: (stage.0 + stage.2 / 2.0 - 32.0, stage.1 + stage.3 / 2.0 - 32.0, 64.0, 64.0),
            compact,
        };
        self.iv.layout(stage);
        // The titles keep at least 120 px.
        let acts = self.actions();
        let left = back.0 + back.2 + 8.0 + 120.0;
        self.bar.layout(text, &acts, (left, 10.0, (w - 10.0 - left).max(0.0), 34.0), compact);
        if self.info {
            let rows = self.info_rows_cache();
            let wv = info.2 - 2.0 * INFO_PAD;
            self.kv.layout(text, rows.iter().map(|(k, v)| (k.as_str(), v.as_str())), wv, 0.0);
        }
    }

    fn info_rows_cache(&self) -> Vec<(String, String)> {
        let home = crate::home_dir();
        self.item.as_ref().map(|it| model::info_rows(it, &home, &self.albums)).unwrap_or_default()
    }

    /// The decode box for the stage at the current zoom.
    pub fn want_box(&self) -> (u32, u32) {
        let st = self.lay.stage;
        let (sw, sh) = self.iv.source();
        if self.iv.is_fit() {
            let s = self.iv.fit_scale();
            return (((sw as f32 * s).ceil() as u32).max(1).min(st.2.ceil() as u32).max(1), ((sh as f32 * s).ceil() as u32).max(1).min(st.3.ceil() as u32).max(1));
        }
        let mut s = self.iv.wanted_scale();
        let px = sw as f32 * sh as f32 * s * s;
        if px > MAX_DECODE {
            s *= (MAX_DECODE / px).sqrt();
        }
        (((sw as f32 * s).ceil() as u32).max(1), ((sh as f32 * s).ceil() as u32).max(1))
    }
}

impl Photos {
    pub fn open_viewer(&mut self, cx: &mut Cx<Self>, idx: usize, slideshow: bool) {
        if idx >= self.rows.len() {
            return;
        }
        self.selecting = false;
        self.sel.clear();
        self.menu = None;
        let mut v = Viewer::new(idx);
        v.show(&self.db, &self.home, &self.rows, idx);
        if slideshow {
            v.start_slideshow();
        }
        self.viewer = Some(v);
        self.fx.reset();
        self.layout_viewer();
        self.want_viewer();
        cx.mark(self.id);
    }

    /// Opens the picture at `path` (a double click in Files): the library's
    /// own when it has it, else the file as it is.
    pub fn open_file(&mut self, cx: &mut Cx<Self>, path: &Path) {
        if let Some(id) = store::id_at(&self.db, USER, path) {
            self.open_id(cx, id);
            if self.viewer.as_ref().is_some_and(|v| v.id == id) {
                return;
            }
        }
        if self.editor.is_some() {
            self.close_editor(cx);
        }
        if lite_photos_core::media::kind_of(path).is_none() || !path.is_file() {
            return self.fail("plugin.photos.toast.loadFailed", path.display());
        }
        let loose = beside(path);
        let idx = loose.iter().position(|p| p == path).unwrap_or(0);
        self.selecting = false;
        self.sel.clear();
        self.menu = None;
        let mut v = Viewer::new(idx);
        v.loose = loose;
        v.show(&self.db, &self.home, &self.rows, idx);
        self.viewer = Some(v);
        self.fx.reset();
        self.layout_viewer();
        self.want_viewer();
        cx.mark(self.id);
    }

    pub fn layout_viewer(&mut self) {
        if self.face.is_some() {
            self.face_edits();
            return crate::view::layout(self);
        }
        let (w, h) = (self.w, self.h);
        if let Some(v) = &mut self.viewer {
            v.layout(&self.text, w, h);
        }
        if let Some(e) = &mut self.editor {
            e.layout(&self.text, w, h);
        }
    }

    pub fn close_viewer(&mut self, cx: &mut Cx<Self>) {
        self.face_left();
        let Some(v) = self.viewer.take() else { return };
        if let Some(th) = &mut self.thumbs {
            th.drop_full();
        }
        // Back in the grid, on the photo the viewer ended at.
        if let Some(i) = self.rows.iter().position(|r| r.id == v.id) {
            let over = crate::view::over(self);
            if let Some(r) = model::row_of_item(&self.grid.rows, i) {
                let (top, bottom) = (self.lay.grid_y + r.top - over, self.lay.grid_y + r.top + r.height);
                let off = self.scroll.offset();
                if top < off || bottom > off + self.lay.body.3 {
                    self.scroll.jump((top - 60.0).max(0.0));
                }
            }
        }
        drop(v);
        crate::trim_heap();
        self.fx.reset();
        if self.face.is_some() {
            self.relayout(cx);
        }
        cx.mark(self.id);
    }

    /// Asks for the photo on screen at its box, then its neighbours.
    pub fn want_viewer(&mut self) {
        let Some(v) = &self.viewer else { return };
        let Some(th) = &mut self.thumbs else { return };
        let (bw, bh) = v.want_box();
        let mut keys = Vec::new();
        if let Some(src) = &v.src {
            keys.push(((v.id, v.version(), bw, bh), src.clone()));
        }
        // The neighbours at the stage size.
        let st = v.lay.stage;
        let beside = [v.index + 1, v.index.wrapping_sub(1)];
        let list = if v.loose.is_empty() {
            let near: Vec<i64> = beside.iter().filter_map(|i| self.rows.get(*i)).map(|r| r.id).collect();
            store::sources(&self.db, USER, &self.home, &near)
        } else {
            let items = beside.iter().filter_map(|i| store::loose(v.loose.get(*i)?));
            Ok(items.map(|it| (it.id, store::loose_source(&self.home, &it))).collect())
        };
        if let Ok(list) = list {
            for (id, s) in list {
                let item_size = lite_photos_core::thumbs::dimensions(&s.path).map(|(w, h)| if lite_photos_core::meta::swaps_axes(s.orientation) ^ (s.rotation.rem_euclid(180) == 90) { (h, w) } else { (w, h) });
                let (w, h) = item_size.unwrap_or((st.2 as u32, st.3 as u32));
                let sc = (st.2 / w as f32).min(st.3 / h as f32).min(1.0);
                let b = (((w as f32 * sc).ceil() as u32).max(1), ((h as f32 * sc).ceil() as u32).max(1));
                keys.push(((id, s.mtime * 4 + s.rotation.rem_euclid(360) / 90, b.0, b.1), s));
            }
        }
        th.want_full(keys);
    }

    pub fn viewer_step(&mut self, cx: &mut Cx<Self>, dir: i32) {
        let Some(v) = &mut self.viewer else { return };
        let n = if v.loose.is_empty() { self.rows.len() } else { v.loose.len() };
        if n == 0 {
            return;
        }
        let next = v.index as i64 + dir as i64;
        let next = if next < 0 || next >= n as i64 {
            if v.slideshow && dir > 0 {
                0
            } else {
                return;
            }
        } else {
            next as usize
        };
        v.show(&self.db, &self.home, &self.rows, next);
        self.layout_viewer();
        self.want_viewer();
        cx.mark(self.id);
    }

    /// After a change (favourite, rotate, trash): the item again, or the next
    /// one when it left the listing.
    pub fn viewer_after_change(&mut self, cx: &mut Cx<Self>) {
        // A file of its own does not follow the library.
        let Some(v) = self.viewer.as_mut().filter(|v| v.loose.is_empty()) else { return };
        if self.rows.is_empty() {
            return self.close_viewer(cx);
        }
        let idx = self.rows.iter().position(|r| r.id == v.id).unwrap_or_else(|| v.index.min(self.rows.len() - 1));
        let (info, slideshow, iv) = (v.info, v.slideshow, v.iv.clone());
        let same = self.rows[idx].id == v.id;
        v.show(&self.db, &self.home, &self.rows, idx);
        v.info = info;
        v.slideshow = slideshow;
        if same && iv.source() == v.iv.source() {
            v.iv = iv;
        }
        self.layout_viewer();
        self.want_viewer();
        cx.mark(self.id);
    }

    pub fn viewer_tick(&mut self, cx: &mut Cx<Self>, now: Instant) {
        let Some(v) = &mut self.viewer else { return };
        if v.settle_at.is_some_and(|t| now >= t) {
            v.settle_at = None;
            self.want_viewer();
            self.face_finer();
            cx.mark_area(self.id, self.viewer.as_ref().map(|v| v.lay.stage).unwrap_or_default());
            return;
        }
        if (self.editor.is_none() || self.face.is_some()) && v.slideshow && v.next_at.is_some_and(|t| now >= t) {
            v.next_at = None;
            self.viewer_step(cx, 1);
        }
    }

    pub fn viewer_act(&mut self, cx: &mut Cx<Self>, a: Act) {
        let Some(v) = &mut self.viewer else { return };
        let id = v.id;
        // The keys ask for what the bar of a loose file does not have.
        if !v.loose.is_empty() && !matches!(a, Act::Info | Act::Slideshow | Act::StopSlideshow | Act::Play) {
            return;
        }
        match a {
            Act::Favorite | Act::Unfavorite => self.set_favorite(cx, vec![id], a == Act::Favorite),
            Act::Info if self.face.is_some() => self.face_grow(cx, "place"),
            Act::Edit if self.face.is_some() => self.face_grow(cx, "light"),
            Act::Info => {
                v.info = !v.info;
                self.layout_viewer();
                self.want_viewer();
                cx.mark(self.id);
            }
            Act::Slideshow => {
                v.start_slideshow();
                self.layout_viewer();
                cx.mark(self.id);
            }
            Act::StopSlideshow => {
                v.stop_slideshow();
                self.layout_viewer();
                cx.mark(self.id);
            }
            Act::RotateLeft => self.rotate(cx, id, -1),
            Act::RotateRight => self.rotate(cx, id, 1),
            Act::Edit => self.open_editor(cx, id),
            Act::Share => self.ask_download(cx, vec![id]),
            Act::Trash => self.trash(cx, vec![id]),
            Act::Restore => self.restore(cx, vec![id]),
            Act::DeleteForever => self.ask_confirm(cx, crate::ConfirmFor::DeleteForever(vec![id])),
            Act::More => {
                let anchor = v.bar.rect_of(Act::More).unwrap_or((self.w - 40.0, 8.0, 36.0, 36.0));
                let mut entries = vec![Entry::Item(MenuItem::new(1, Act::AddToAlbum.label(), Act::AddToAlbum.icon()))];
                if matches!(self.view.kind, crate::Kind::Album(_)) {
                    entries.push(Entry::Item(MenuItem::new(2, Act::Cover.label(), Act::Cover.icon())));
                    entries.push(Entry::Item(MenuItem::new(3, Act::RemoveFromAlbum.label(), Act::RemoveFromAlbum.icon())));
                }
                entries.push(Entry::Item(MenuItem::new(4, Act::Download.label(), Act::Download.icon())));
                entries.push(Entry::Item(MenuItem::new(5, Act::CopyTo.label(), Act::CopyTo.icon())));
                let video = v.video;
                if self.background_file(id).is_some() {
                    entries.push(Entry::Item(MenuItem::new(7, Act::Background.label(), Act::Background.icon())));
                }
                if video {
                    entries.push(Entry::Item(MenuItem::new(6, Act::Play.label(), Act::Play.icon())));
                }
                let m = ContextMenu::open(&self.text, entries, anchor, (self.w, self.h));
                self.menu = Some((m, MenuFor::Viewer));
                cx.mark(self.id);
            }
            Act::Play => play(v.item.as_ref()),
            _ => {}
        }
    }

    /// An item of the viewer's More menu.
    pub fn viewer_menu(&mut self, cx: &mut Cx<Self>, id: u32) {
        let Some(v) = &self.viewer else { return };
        let pid = v.id;
        match id {
            1 => self.open_pick(cx, vec![pid]),
            2 => self.set_cover(cx, pid),
            3 => self.remove_from_album(cx, vec![pid]),
            4 => self.ask_download(cx, vec![pid]),
            5 => self.ask_copy_to(cx, vec![pid]),
            6 => play(v.item.as_ref()),
            7 => self.set_background(cx, pid),
            _ => {}
        }
    }

    pub fn viewer_hit(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32, y: f32) {
        match h {
            Hit::Back => {
                if self.viewer.as_ref().is_some_and(|v| v.slideshow) {
                    if let Some(v) = &mut self.viewer {
                        v.stop_slideshow();
                    }
                }
                self.close_viewer(cx);
            }
            Hit::VPrev => self.viewer_step(cx, -1),
            Hit::VNext => self.viewer_step(cx, 1),
            Hit::VInfoClose => self.viewer_act(cx, Act::Info),
            Hit::VPlay => {
                if let Some(v) = &self.viewer {
                    play(v.item.as_ref());
                }
            }
            Hit::Bar(BarId::Viewer, a) => self.viewer_act(cx, a),
            Hit::BarMore(BarId::Viewer) => {
                if let Some(v) = &self.viewer {
                    let acts = v.actions();
                    let folded = v.bar.folded.clone();
                    let anchor = v.bar.more.unwrap_or((x, y, 1.0, 1.0));
                    let entries = folded.iter().filter_map(|id| acts.iter().find(|a| a.id == *id)).map(|a| Entry::Item(MenuItem::new(a.id as u32, a.label, a.id.icon()).disabled(a.disabled))).collect();
                    let m = ContextMenu::open(&self.text, entries, anchor, (self.w, self.h));
                    self.menu = Some((m, MenuFor::Folded(BarId::Viewer)));
                    cx.mark(self.id);
                }
            }
            Hit::VStage => {
                let now = Instant::now();
                let Some(v) = &mut self.viewer else { return };
                let double = v.last_click.is_some_and(|t| now.duration_since(t) < crate::DOUBLE_CLICK);
                v.last_click = Some(now);
                if double {
                    v.last_click = None;
                    if v.iv.toggle(x, y) {
                        v.settle_at = Some(now + SETTLE);
                        cx.mark_area(self.id, v.lay.stage);
                    }
                } else {
                    v.drag = Some((x, y));
                    v.dragged = false;
                }
            }
            _ => {}
        }
    }

    /// Pointer events while the viewer is open (and no menu or dialog).
    pub fn viewer_pointer(&mut self, cx: &mut Cx<Self>, ev: &Pointer) -> bool {
        let Some(v) = &mut self.viewer else { return false };
        match *ev {
            Pointer::Motion { x, y } => {
                if let Some((px, py)) = v.drag {
                    if v.iv.can_pan() && v.iv.pan(x - px, y - py) {
                        v.dragged = true;
                        cx.mark_area(self.id, v.lay.stage);
                    }
                    v.drag = Some((x, y));
                    return true;
                }
            }
            Pointer::Release { button: BTN_LEFT, .. } => {
                if v.drag.take().is_some() && v.dragged {
                    v.dragged = false;
                    cx.mark_area(self.id, v.lay.stage);
                    return true;
                }
            }
            Pointer::Scroll { dy, .. } => {
                let (x, y) = self.pointer;
                if inside(v.lay.stage, x, y) && !(v.info && inside(v.lay.info, x, y)) {
                    if v.iv.wheel(dy, x, y) {
                        v.settle_at = Some(Instant::now() + SETTLE);
                        cx.mark_area(self.id, v.lay.stage);
                    }
                    return true;
                }
            }
            Pointer::Press { button: BTN_RIGHT, .. } => return true,
            _ => {}
        }
        false
    }

    pub fn viewer_key(&mut self, cx: &mut Cx<Self>, k: Key) -> bool {
        let Some(v) = &mut self.viewer else { return false };
        let (cx_, cy_) = (v.lay.stage.0 + v.lay.stage.2 / 2.0, v.lay.stage.1 + v.lay.stage.3 / 2.0);
        match (k.code, k.ch) {
            (code::RIGHT, _) => self.viewer_step(cx, 1),
            (code::LEFT, _) => self.viewer_step(cx, -1),
            (code::ESC, _) => {
                if v.slideshow {
                    v.stop_slideshow();
                    self.layout_viewer();
                    cx.mark(self.id);
                } else {
                    self.close_viewer(cx);
                }
            }
            (code::DELETE, _) => {
                if !v.trashed() && v.loose.is_empty() {
                    let id = v.id;
                    self.trash(cx, vec![id]);
                }
            }
            (_, Some('+')) | (_, Some('=')) => {
                let z = v.iv.zoom() * 1.4;
                if v.iv.zoom_at(z, cx_, cy_) {
                    v.settle_at = Some(Instant::now() + SETTLE);
                    cx.mark_area(self.id, v.lay.stage);
                }
            }
            (_, Some('-')) => {
                let z = v.iv.zoom() / 1.4;
                if v.iv.zoom_at(z, cx_, cy_) {
                    v.settle_at = Some(Instant::now() + SETTLE);
                    cx.mark_area(self.id, v.lay.stage);
                }
            }
            (_, Some('0')) => {
                v.iv.reset();
                cx.mark_area(self.id, v.lay.stage);
            }
            (_, Some('i')) => self.viewer_act(cx, Act::Info),
            (_, Some('f')) => {
                if let Some(fav) = v.item.as_ref().filter(|i| i.trashed_at.is_none() && v.loose.is_empty()).map(|i| i.favorite) {
                    let id = v.id;
                    self.set_favorite(cx, vec![id], !fav);
                }
            }
            (_, Some(' ')) => {
                let a = if v.slideshow { Act::StopSlideshow } else { Act::Slideshow };
                self.viewer_act(cx, a);
            }
            (_, Some('e')) => self.viewer_act(cx, Act::Edit),
            _ => return false,
        }
        true
    }
}

/// A video plays in the app that opens videos.
fn play(item: Option<&Item>) {
    if let Some(it) = item {
        lite_core::open::later(it.file_path());
    }
}

/// The pictures of the folder of `path`, by name: what the arrows walk.
fn beside(path: &Path) -> Vec<PathBuf> {
    let is_photo = |p: &PathBuf| lite_photos_core::media::kind_of(p) == Some(lite_photos_core::media::Kind::Photo);
    let dir = path.parent().and_then(|d| std::fs::read_dir(d).ok());
    let mut v: Vec<PathBuf> = dir.into_iter().flatten().flatten().map(|e| e.path()).filter(|p| is_photo(p)).take(5000).collect();
    if !v.iter().any(|p| p == path) {
        v.push(path.to_path_buf());
    }
    v.sort_by_cached_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    v
}

// ---------- painting ----------

pub fn paint(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(lite_ui::R, Hit)>) {
    let Some(v) = &p.viewer else { return };
    let lay = v.lay;
    let (w, h) = (p.w, p.h);
    let white = rgba(255, 255, 255, 0.94);
    let dim = rgba(255, 255, 255, 0.62);
    fill_rect(cv, 0.0, 0.0, w, h, rgba(11, 11, 13, 1.0));
    hits.push(((0.0, 0.0, w, h), Hit::Modal));
    // The picture.
    hits.push((lay.stage, Hit::VStage));
    let st = lay.stage;
    if cv.visible(st.0, st.1, st.2, st.3) {
        let quality = if v.drag.is_some() && v.dragged || v.settle_at.is_some() { Quality::Fast } else { Quality::Best };
        let want = v.want_box();
        let key = (v.id, v.version(), want.0, want.1);
        let th = p.thumbs.as_mut();
        let pm = th.and_then(|th| th.full(key).or_else(|| th.full_any(v.id, v.version())).map(|(pm, _)| pm).or_else(|| th.any(v.id)));
        match pm {
            Some(pm) => {
                let d = v.iv.dest();
                paint_scaled(cv, pm.as_ref().as_ref(), d, st, quality);
            }
            None => {
                let failed = p.thumbs.as_ref().is_some_and(|t| t.full_failed.contains(&v.id));
                let ic = if v.video { "ui/video" } else { "ui/image" };
                icon::draw(cv, ic, st.0 + st.2 / 2.0, st.1 + st.3 / 2.0, if failed { 40.0 } else { 28.0 }, rgba(255, 255, 255, 0.25));
            }
        }
        if v.video {
            let r = lay.play;
            hits.push((r, Hit::VPlay));
            IconButton::new("ui/play").over_picture().size(26.0).paint(cv, r, p.fx.get(Hit::VPlay));
        }
        // Previous and next, hidden while a slideshow plays.
        if !v.slideshow {
            if v.index > 0 {
                hits.push((lay.prev, Hit::VPrev));
                IconButton::new("ui/chevron-left").over_picture().size(20.0).paint(cv, lay.prev, p.fx.get(Hit::VPrev));
            }
            if v.index + 1 < v.total {
                hits.push((lay.next, Hit::VNext));
                IconButton::new("ui/chevron-right").over_picture().size(20.0).paint(cv, lay.next, p.fx.get(Hit::VNext));
            }
        }
    } else {
        lite_ui::geom::keep_hits(hits, &p.prev_hits, st);
    }
    // The top bar.
    let b = lay.bar;
    if cv.visible(b.0, b.1, b.2, b.3) {
        fill_rect(cv, b.0, b.1, b.2, b.3, rgba(11, 11, 13, 0.92));
        hits.push((lay.back, Hit::Back));
        IconButton::new("ui/chevron-left").color(white).paint(cv, lay.back, p.fx.get(Hit::Back));
        let tx = lay.back.0 + lay.back.2 + 10.0;
        let room = v.bar.placed.first().map(|pl| pl.rect.0).or(v.bar.more.map(|m| m.0)).unwrap_or(b.2) - tx - 8.0;
        let title = model::taken_label(v.ts, false);
        p.text.draw_fit(cv, &title, tx, 24.0, 14.0, Weight::Bold, white, room);
        let mut sub = format!("{} / {}", v.index + 1, v.total);
        if let Some(it) = &v.item {
            let place = it.place_label();
            if !place.is_empty() {
                sub.push_str(" · ");
                sub.push_str(&place);
            }
        }
        p.text.draw_fit(cv, &sub, tx, 41.0, 12.5, Weight::Regular, dim, room);
        let acts = v.actions();
        for pl in &v.bar.placed {
            hits.push((pl.rect, Hit::Bar(BarId::Viewer, pl.id)));
        }
        if let Some(r) = v.bar.more {
            hits.push((r, Hit::BarMore(BarId::Viewer)));
        }
        let fx = &p.fx;
        v.bar.paint_with(cv, &mut p.text, &acts, |a| fx.get(Hit::Bar(BarId::Viewer, a)), fx.get(Hit::BarMore(BarId::Viewer)), |cv, _, a, x, y, _| {
            let on = acts.iter().find(|x| x.id == a).is_some_and(|x| x.active);
            let off = acts.iter().find(|x| x.id == a).is_some_and(|x| x.disabled);
            let c = if off {
                rgba(255, 255, 255, 0.3)
            } else if on {
                theme::current().color("palette.accent")
            } else if a.danger() {
                rgba(255, 140, 130, 0.95)
            } else {
                white
            };
            icon::draw(cv, a.icon(), x, y, 19.0, c);
            true
        });
    } else {
        lite_ui::geom::keep_hits(hits, &p.prev_hits, b);
    }
    // The info panel.
    if v.info {
        let r = lay.info;
        if cv.visible(r.0, r.1, r.2, r.3) {
            let th = theme::current();
            fill_rect(cv, r.0, r.1, r.2, r.3, th.color("palette.tone"));
            hits.push((r, Hit::Modal));
            p.text.draw(cv, crate::t("plugin.photos.viewer.info"), r.0 + INFO_PAD, r.1 + 36.0, lite_ui::media::HEADING, Weight::Bold, th.color("palette.text"));
            hits.push((lay.info_close, Hit::VInfoClose));
            IconButton::new("ui/close").size(17.0).color(th.color("palette.muted")).paint(cv, lay.info_close, p.fx.get(Hit::VInfoClose));
            let fg = th.color("palette.text");
            lite_ui::canvas::clipped(cv, (r.0, r.1 + 56.0, r.2, r.3 - 56.0), |cv| {
                v.kv.paint(cv, &mut p.text, r.0 + INFO_PAD, r.1 + 56.0, r.2 - 2.0 * INFO_PAD, |_| 0.0, |_| fg);
            });
        } else {
            lite_ui::geom::keep_hits(hits, &p.prev_hits, r);
        }
    }
}
