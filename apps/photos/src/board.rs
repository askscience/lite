//! The board of one photo ([`crate::face`]): the picture, its light with the histogram,
//! the crop, the looks, where it was taken and its albums around it. The recipe of the
//! editor ([`crate::editor`]) is changed right there, and every change of it is a point of
//! the thread: before and after are one touch away.

use std::rc::Rc;
use std::time::Instant;

use lite_photos_core::edit::{self, Recipe, DIAL_RANGE, RATIOS};
use lite_photos_core::store::{self, Filter};
use lite_ui::app::{Cx, Pointer, BTN_RIGHT};
use lite_ui::canvas::{clipped, fill_rrect, round_corners, shade_down};
use lite_ui::imageview::{paint_scaled, Quality};
use lite_ui::loom::{Grow, Knot, Mark, Out, Pen, Place, Tile, AMBER, BLUE, GREEN, PINK, VIOLET};
use lite_ui::menu::{ContextMenu, Entry, Item as MenuItem};
use lite_ui::text::baseline;
use lite_ui::tiny_skia::{Color, FillRule, PathBuilder, Pixmap, Transform};
use lite_ui::{chrome, color::fade, icon, keys::code, Key, Weight, R};

use crate::editor::{dial_label, dial_value, ratio_label, CropDrag, Editor, Mode};
use crate::face::{heading, on_picture, units, Bd, Open};
use crate::viewer::{VLay, MAX_DECODE, SETTLE};
use crate::{model, t, view, Act, BarId, Hit, Kind, MenuFor, Photos, PromptFor, View, DOUBLE_CLICK, USER};

const SIDE: Place = [0.0, 0.0, 3.5, 4.0];
const GROWN: Place = [3.5, 0.0, 1.5, 4.0];

const PHOTO: [Tile; 6] = [
    Tile::main("pic", [0.0, 0.0, 4.0, 3.0], AMBER).grows(Grow::Places(&[("pic", [0.0, 0.0, 4.0, 4.0]), ("light", [4.0, 0.0, 1.0, 3.0]), ("crop", [4.0, 3.0, 1.0, 1.0])])),
    Tile::tool("light", [4.0, 0.0, 1.0, 3.0], AMBER).grows(Grow::Places(&[("light", GROWN), ("pic", [0.0, 0.0, 3.5, 3.0]), ("looks", [0.0, 3.0, 1.75, 1.0]), ("crop", [1.75, 3.0, 1.75, 1.0])])),
    Tile::tool("crop", [0.0, 3.0, 1.45, 1.0], BLUE).grows(Grow::Places(&[("crop", GROWN), ("pic", SIDE)])),
    Tile::tool("looks", [1.45, 3.0, 1.4, 1.0], VIOLET).grows(Grow::Places(&[("looks", GROWN), ("pic", SIDE)])),
    Tile::tool("place", [2.85, 3.0, 1.15, 1.0], GREEN).filled().calm().grows(Grow::Places(&[("place", GROWN), ("pic", SIDE)])),
    Tile::tool("within", [4.0, 3.0, 1.0, 1.0], PINK).grows(Grow::Places(&[("within", GROWN), ("pic", SIDE)])),
];

/// A film, or a picture that cannot be edited: what is known of it.
const PLAIN: [Tile; 3] = [
    Tile::main("pic", [0.0, 0.0, 4.0, 4.0], AMBER).grows(Grow::Beside(&[])),
    Tile::tool("place", [4.0, 0.0, 1.0, 2.0], GREEN).filled().calm().grows(Grow::Places(&[("place", GROWN), ("pic", SIDE)])),
    Tile::tool("within", [4.0, 2.0, 1.0, 2.0], PINK).grows(Grow::Places(&[("within", GROWN), ("pic", SIDE)])),
];

/// The looks: a name and the dials that make it.
const LOOKS: [(&str, [f32; 8]); 6] = [
    ("plugin.image.crop.original", [0.0; 8]),
    ("lite.photos.look.vivid", [0.0, 12.0, 0.0, 45.0, 8.0, 0.0, 0.0, 0.0]),
    ("lite.photos.look.soft", [14.0, -32.0, 0.0, 0.0, -22.0, 0.0, 0.0, 0.0]),
    ("plugin.image.oneClick.grayscale", [0.0, 12.0, 0.0, 0.0, -100.0, 0.0, 0.0, 0.0]),
    ("lite.photos.look.dramatic", [-6.0, 38.0, 0.0, 0.0, -18.0, 0.0, 0.0, 40.0]),
    ("plugin.image.dial.vignette", [0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 0.0, 65.0]),
];

/// The dials of the small widget: light, contrast, color.
const FEW: [usize; 4] = [0, 1, 4, 2];
/// The ratios of the small widget: the whole picture and the common ones.
const SHAPES: [usize; 5] = [1, 2, 3, 5, 6];
const BINS: usize = 48;

fn look_of(r: &Recipe) -> Option<usize> {
    LOOKS.iter().position(|l| l.1 == r.dials)
}

/// What changed from `a` to `b`, and its color.
fn called(a: &Recipe, b: &Recipe) -> (String, u32) {
    let dials: Vec<usize> = (0..8).filter(|i| a.dials[*i] != b.dials[*i]).collect();
    if b.is_identity() {
        return (t("plugin.image.crop.original").into(), BLUE);
    }
    if a.turns != b.turns {
        let left = (a.turns + 3) % 4 == b.turns;
        return (if left { Act::RotateLeft } else { Act::RotateRight }.label().into(), BLUE);
    }
    if a.flip_h != b.flip_h || a.flip_v != b.flip_v {
        return (if a.flip_h != b.flip_h { Act::FlipH } else { Act::FlipV }.label().into(), BLUE);
    }
    match dials.as_slice() {
        [] => (t("plugin.image.mode.crop").into(), BLUE),
        [i] if look_of(b).is_none() => (dial_label(*i).into(), AMBER),
        _ => match look_of(b) {
            Some(i) => (t(LOOKS[i].0).into(), VIOLET),
            None => (t("plugin.image.dock.adjust").into(), AMBER),
        },
    }
}

/// How much of a picture is dark or bright, from 0 to 1 in each part.
fn light_of(pm: &Pixmap) -> Vec<f32> {
    let mut n = [0u32; BINS];
    // One pixel in seven says the same.
    for px in pm.data().chunks_exact(4).step_by(7) {
        let l = (px[0] as usize * 54 + px[1] as usize * 183 + px[2] as usize * 19) / 256;
        n[l * BINS / 256] += 1;
    }
    let at = |i: isize| n.get(i.clamp(0, BINS as isize - 1) as usize).copied().unwrap_or(0) as f32;
    let soft: Vec<f32> = (0..BINS as isize).map(|i| (at(i - 1) + 2.0 * at(i) + at(i + 1)).sqrt()).collect();
    let most = soft.iter().copied().fold(1.0, f32::max);
    soft.into_iter().map(|v| v / most).collect()
}

impl Photos {
    /// Whether the crop is being made: its widget has grown.
    fn cropping(&self) -> bool {
        self.editor.as_ref().is_some_and(|e| e.mode == Mode::Crop)
    }

    /// The photo that shows can be changed right away: its recipe is read, the one of the
    /// photo before is kept.
    pub fn face_edits(&mut self) {
        let Some(v) = &self.viewer else { return };
        let (id, item, src) = (v.id, v.item.clone(), v.src.clone());
        let fits = v.loose.is_empty() && !v.trashed() && item.as_ref().is_some_and(|i| !i.is_video() && lite_photos_core::media::is_decodable(&i.ext));
        let place = item.as_ref().filter(|_| v.loose.is_empty()).map(|i| i.place_key.clone()).unwrap_or_default();
        let albums: Vec<i64> = if v.loose.is_empty() { store::item_albums(&self.db, USER, id).unwrap_or_default().iter().filter_map(|a| a["id"].as_i64()).collect() } else { Vec::new() };
        let here = if place.is_empty() { 0 } else { store::count(&self.db, USER, &Filter { place_key: Some(place), ..Filter::default() }).unwrap_or(0) };
        let turned = |e: &Editor| src.as_ref().is_none_or(|s| (e.src.mtime, e.src.rotation) != (s.mtime, s.rotation));
        let same = self.editor.as_ref().is_some_and(|e| fits && e.item.id == id);
        let fresh = same && !self.editor.as_ref().is_some_and(turned);
        if !same {
            self.face_left();
        }
        let Some(f) = &mut self.face else { return };
        let o = &mut f.open;
        if o.id != id {
            *o = Open { id, ..Open::default() };
        }
        (o.albums, o.here) = (albums, here);
        let (Some(item), Some(src)) = (item.filter(|_| fits), src) else { return };
        if fresh {
            return;
        }
        let kept = self.editor.take().map(|e| {
            self.wanted_base = self.wanted_base.max(e.render_gen);
            e.recipe
        });
        let recipe = kept.unwrap_or_else(|| edit::load(&self.db, USER, id).unwrap_or_default());
        if o.steps.is_empty() {
            o.steps.push((Knot { name: t("plugin.image.crop.original").into(), hue: BLUE }, Recipe::default()));
            if !recipe.is_identity() {
                let (name, hue) = called(&Recipe::default(), &recipe);
                o.steps.push((Knot { name, hue }, recipe.clone()));
            }
            o.cur = o.steps.len() - 1;
        }
        o.asked = 0;
        let mut e = Editor::new(item, src, recipe);
        let r = f.loom.area("pic").unwrap_or((0.0, 0.0, self.w * 0.8, self.h * 0.7));
        e.lay.stage = r;
        // The numbers of the pictures on their way go on: a late one is of another photo.
        e.gen = self.wanted_base + 1;
        (e.render_gen, e.shown_gen) = (e.gen, e.gen + 1);
        self.wanted_base = e.gen;
        if let Some(th) = &mut self.thumbs {
            let (w, h) = e.base_box();
            th.want_base(e.gen, e.src.clone(), w, h);
        }
        self.editor = Some(e);
    }

    /// The photo is left: its recipe is kept.
    pub fn face_left(&mut self) {
        if self.face.is_none() {
            return;
        }
        if let Some((id, name)) = self.viewer.as_ref().filter(|v| v.loose.is_empty()).and_then(|v| v.item.as_ref()).map(|i| (i.id, i.name.clone())) {
            self.face_was(id, &name);
        }
        let Some(e) = self.editor.take() else { return };
        self.wanted_base = self.wanted_base.max(e.render_gen);
        if edit::load(&self.db, USER, e.item.id).unwrap_or_default() != e.recipe {
            if let Err(err) = edit::save(&self.db, USER, e.item.id, &e.recipe) {
                self.fail("plugin.photos.toast.saveFailed", err);
            }
        }
    }

    pub(crate) fn lay_out_photo(&mut self) {
        let (Some(f), Some(v)) = (&mut self.face, &mut self.viewer) else { return };
        self.lay.compact = self.w <= chrome::NARROW;
        let tiles: &[Tile] = if self.editor.is_some() { &PHOTO } else if v.loose.is_empty() { &PLAIN } else { &PLAIN[..2] };
        f.loom.set(tiles);
        f.loom.resize(self.w, self.h);
        let pic = f.loom.area("pic").unwrap_or_default();
        v.lay = VLay { stage: pic, compact: self.lay.compact, ..VLay::default() };
        v.iv.layout(pic);
        if let Some(r) = f.loom.body("place", 48.0).filter(|_| f.loom.grown() == Some("place")) {
            v.lay.info = r;
            let rows = v.item.as_ref().map(|it| model::info_rows(it, &self.home, &v.albums)).unwrap_or_default();
            v.kv.layout(&self.text, rows.iter().map(|(k, v)| (k.as_str(), v.as_str())), r.2, 0.0);
        }
        let mut knots = vec![Knot { name: t("plugin.photos.section.library").into(), hue: BLUE }];
        knots.extend(f.open.steps.iter().map(|s| s.0.clone()));
        let cur = if self.editor.is_some() { f.open.cur + 1 } else { 1 };
        if self.editor.is_none() {
            knots.push(Knot { name: v.item.as_ref().map(|i| crate::face::stem(&i.name)).unwrap_or_default(), hue: AMBER });
        }
        f.loom.knots(knots, cur);
        let Some(e) = &mut self.editor else { return };
        e.lay.stage = pic;
        if f.loom.grown() == Some("crop") {
            let own = 24.0;
            e.iv.layout((pic.0 + own, pic.1 + own, pic.2 - 2.0 * own, pic.3 - 2.0 * own));
            let (w, h) = e.turned_size();
            e.iv.set_source(w, h);
            e.iv.reset();
        } else {
            let (w, h) = e.original_size();
            let (w, h) = e.recipe.out_size(w, h);
            v.iv.set_source(w, h);
        }
    }

    /// Another widget of the photo has grown.
    pub(crate) fn photo_grew(&mut self, cx: &mut Cx<Self>) {
        let crop = self.face.as_ref().is_some_and(|f| f.loom.grown() == Some("crop"));
        view::layout(self);
        if self.editor.is_some() && crop != self.cropping() {
            self.set_mode(cx, if crop { Mode::Crop } else { Mode::Adjust });
        }
        self.want_viewer();
        self.face_finer();
        cx.mark(self.id);
    }

    /// The recipe changed: a point more, unless it is the one looked at.
    pub fn face_edited(&mut self, cx: &mut Cx<Self>) {
        if let (Some(f), Some(e)) = (&mut self.face, &self.editor) {
            let (o, r) = (&mut f.open, &e.recipe);
            if let Some((_, was)) = o.steps.get(o.cur).filter(|s| s.1 != *r) {
                let (name, hue) = called(was, r);
                o.steps.truncate(o.cur + 1);
                // The same thing changed again stays one point.
                if o.cur > 0 && o.steps[o.cur].0.name == name && !r.is_identity() {
                    o.steps[o.cur].1 = r.clone();
                } else {
                    o.steps.push((Knot { name, hue }, r.clone()));
                    if o.steps.len() > 40 {
                        o.steps.remove(1);
                    }
                }
                o.cur = o.steps.len() - 1;
            }
        }
        view::layout(self);
        self.face_finer();
        cx.mark(self.id);
    }

    /// The recipe as it was at point `i`.
    fn photo_go(&mut self, cx: &mut Cx<Self>, i: usize) {
        let (Some(f), Some(e)) = (&mut self.face, &mut self.editor) else { return };
        let Some((_, r)) = f.open.steps.get(i) else { return };
        if e.recipe.crop != r.crop {
            e.ratio = 0;
        }
        e.recipe = r.clone();
        f.open.cur = i;
        e.sync_dials();
        self.edited(cx);
    }

    /// Asks for a finer picture under the recipe when what shows needs it: a zoom, a part
    /// cut out of a large photo.
    pub fn face_finer(&mut self) {
        let (Some(f), Some(e), Some(v), Some(th)) = (&mut self.face, &mut self.editor, &self.viewer, &mut self.thumbs) else { return };
        let Some(base) = e.base.as_ref().filter(|_| !e.recipe.is_identity() && e.mode == Mode::Adjust) else { return };
        let (ow, oh) = e.original_size();
        let part = v.want_box().0 as f32 / v.iv.source().0.max(1) as f32;
        let most = (MAX_DECODE / (ow as f32 * oh as f32)).sqrt();
        let part = part.min(1.0).min(most);
        let w = (ow as f32 * part).ceil() as u32;
        if w as f32 > base.width() as f32 * 1.15 && f.open.asked != w {
            f.open.asked = w;
            e.gen = self.wanted_base + 1;
            self.wanted_base = e.gen;
            th.want_base(e.gen, e.src.clone(), w, (oh as f32 * part).ceil() as u32);
        }
    }

    /// The picture under the recipe was drawn again.
    pub fn face_rendered(&mut self, cx: &mut Cx<Self>) {
        self.face_finer();
        let (Some(f), Some(e)) = (&mut self.face, &self.editor) else { return };
        if let Some(pm) = &e.preview {
            f.open.light = light_of(pm);
        }
        for id in ["light", "looks"] {
            if let Some(r) = f.loom.area(id) {
                cx.mark_area(self.id, r);
            }
        }
    }

    /// What a menu, a key or a tool asks of the photo.
    pub fn face_act(&mut self, cx: &mut Cx<Self>, a: Act) {
        let cur = self.face.as_ref().map_or(0, |f| f.open.cur);
        match a {
            Act::Undo if cur > 0 => self.photo_go(cx, cur - 1),
            Act::Redo => self.photo_go(cx, cur + 1),
            Act::Undo => {}
            Act::Revert | Act::SaveCopy | Act::FlipH | Act::FlipV => self.editor_act(cx, a),
            Act::AddToAlbum | Act::Cover | Act::RemoveFromAlbum | Act::CopyTo | Act::Background => {
                let n = [Act::AddToAlbum, Act::Cover, Act::RemoveFromAlbum, Act::CopyTo, Act::Background].iter().position(|x| *x == a);
                self.viewer_menu(cx, [1, 2, 3, 5, 7][n.unwrap_or(0)]);
            }
            Act::More => self.photo_menu(cx),
            _ => self.viewer_act(cx, a),
        }
    }

    /// Everything that can be done with the photo, where the pointer is.
    fn photo_menu(&mut self, cx: &mut Cx<Self>) {
        let Some(v) = &self.viewer else { return };
        let mut acts: Vec<Act> = v.actions().iter().filter(|a| !a.disabled && !matches!(a.id, Act::More | Act::Edit | Act::Trash)).map(|a| a.id).collect();
        if v.loose.is_empty() && !v.trashed() {
            if v.video {
                acts.insert(0, Act::Play);
            }
            acts.push(Act::AddToAlbum);
            if matches!(self.view.kind, Kind::Album(_)) {
                acts.extend([Act::Cover, Act::RemoveFromAlbum]);
            }
            acts.push(Act::CopyTo);
            if self.background_file(v.id).is_some() {
                acts.push(Act::Background);
            }
            if let Some(e) = &self.editor {
                acts.push(Act::SaveCopy);
                if !e.recipe.is_identity() {
                    acts.push(Act::Revert);
                }
            }
        }
        let mut entries: Vec<Entry> = acts.iter().map(|a| Entry::Item(MenuItem::new(*a as u32, a.label(), a.icon()))).collect();
        if v.loose.is_empty() && !v.trashed() {
            entries.push(Entry::Separator);
            let mut it = MenuItem::new(Act::Trash as u32, Act::Trash.label(), Act::Trash.icon());
            it.danger = true;
            entries.push(Entry::Item(it));
        }
        let (x, y) = self.pointer;
        self.menu = Some((ContextMenu::at(&self.text, entries, x, y, (self.w, self.h)), MenuFor::Folded(BarId::Viewer)));
        cx.mark(self.id);
    }

    /// The wheel and the right button, which the board leaves to what is under them.
    pub(crate) fn photo_pointer(&mut self, cx: &mut Cx<Self>, ev: &Pointer) -> bool {
        let Some(f) = &self.face else { return false };
        let under = f.loom.under(self.pointer.0, self.pointer.1);
        match *ev {
            Pointer::Press { button: BTN_RIGHT, .. } => {
                if self.viewer.as_ref().is_some_and(|v| lite_ui::geom::inside(v.lay.stage, self.pointer.0, self.pointer.1)) {
                    self.photo_menu(cx);
                }
                true
            }
            Pointer::Scroll { dy } => match under {
                Some(Hit::VStage | Hit::VPrev | Hit::VNext) => {
                    if let Some(v) = &mut self.viewer {
                        if v.iv.wheel(dy, self.pointer.0, self.pointer.1) {
                            v.settle_at = Some(Instant::now() + SETTLE);
                            cx.mark_area(self.id, v.lay.stage);
                        }
                    }
                    true
                }
                Some(Hit::EDial(i)) => {
                    let (i, shift) = (i as usize, cx.modifiers().1);
                    if let Some(e) = &mut self.editor {
                        if e.dials[i].wheel(dy, shift) {
                            e.recipe.dials[i] = e.dials[i].value();
                            self.edited(cx);
                        }
                    }
                    true
                }
                Some(_) => true,
                None => false,
            },
            _ => false,
        }
    }

    /// The keys of the photo; false: they are for the board.
    pub(crate) fn photo_key(&mut self, cx: &mut Cx<Self>, k: &Key, grown: bool) -> bool {
        let letter = k.letter.map(|c| c.to_ascii_lowercase());
        let act = match (k.code, letter) {
            (_, Some('z')) if k.ctrl && k.shift => Act::Redo,
            (_, Some('z')) if k.ctrl => Act::Undo,
            (_, Some('y')) if k.ctrl => Act::Redo,
            (_, Some('s')) if k.ctrl => Act::SaveCopy,
            // Letters alone are words for the assistant.
            (_, Some('i')) if k.ctrl || k.alt => Act::Info,
            (_, Some('e')) if k.ctrl || k.alt => Act::Edit,
            (_, Some('f')) if k.ctrl || k.alt => {
                let fav = self.viewer.as_ref().and_then(|v| v.item.as_ref()).is_some_and(|i| i.favorite);
                if fav { Act::Unfavorite } else { Act::Favorite }
            }
            (code::ESC, _) if grown => return false,
            (code::ESC | code::LEFT | code::RIGHT | code::DELETE, _) => return self.viewer_key(cx, *k),
            _ if !self.cropping() && matches!(k.ch, Some('+' | '=' | '-' | '0' | ' ')) => return self.viewer_key(cx, *k),
            _ => return false,
        };
        if act == Act::SaveCopy && self.editor.is_none() {
            return true;
        }
        self.face_act(cx, act);
        true
    }

    pub(crate) fn photo_out(&mut self, cx: &mut Cx<Self>, out: Out<Hit>, at: (f32, f32)) {
        match out {
            Out::Go(0) => self.close_viewer(cx),
            Out::Go(i) => self.photo_go(cx, i - 1),
            Out::Press(h @ Hit::EDial(i), part) => {
                let double = self.again(i);
                self.slide(cx, h, if double { f32::NAN } else { part.0 }, double);
            }
            Out::Drag(h @ Hit::EDial(_), part, done) => {
                // The second touch that put it back at its middle does not move it.
                if self.face.as_ref().is_some_and(|f| f.open.pressed.is_some()) {
                    self.slide(cx, h, part.0, done);
                }
            }
            Out::Press(Hit::EHandle(k), _) => {
                if let Some(e) = &mut self.editor {
                    e.drag = Some(CropDrag { handle: k, start: at, crop: e.recipe.crop });
                }
            }
            Out::Drag(Hit::EHandle(_), _, done) => {
                let Some(e) = &mut self.editor else { return };
                if e.drag_crop(at.0, at.1) {
                    cx.mark_area(self.id, e.lay.stage);
                }
                if done {
                    e.drag = None;
                    self.edited(cx);
                }
            }
            Out::Press(Hit::VStage, _) => {
                let double = self.again(u8::MAX);
                let Some(v) = &mut self.viewer else { return };
                if double && v.iv.toggle(at.0, at.1) {
                    v.settle_at = Some(Instant::now() + SETTLE);
                }
                if let Some(f) = &mut self.face {
                    (f.open.held, f.open.moved) = (Some(at), double);
                }
            }
            Out::Drag(Hit::VStage, _, done) => {
                let (Some(v), Some(f)) = (&mut self.viewer, &mut self.face) else { return };
                if let Some(was) = f.open.held {
                    f.open.moved |= (at.0 - was.0).hypot(at.1 - was.1) > 4.0;
                    if f.open.moved {
                        if v.iv.can_pan() && v.iv.pan(at.0 - was.0, at.1 - was.1) {
                            cx.mark_area(self.id, v.lay.stage);
                        }
                        f.open.held = Some(at);
                    }
                }
                if done {
                    f.open.held = None;
                    if !f.open.moved && f.loom.grown() != Some("pic") {
                        self.face_grow(cx, "pic");
                    }
                }
            }
            Out::Press(h, _) => self.photo_press(cx, h),
            _ => {}
        }
    }

    /// Whether the same thing was touched a moment ago.
    fn again(&mut self, what: u8) -> bool {
        let Some(f) = &mut self.face else { return false };
        let now = Instant::now();
        let double = f.open.pressed.is_some_and(|(t, w)| w == what && now.duration_since(t) < DOUBLE_CLICK);
        f.open.pressed = (!double).then_some((now, what));
        double
    }

    /// A dial at `part` of its way; back at its middle when it is not a number.
    fn slide(&mut self, cx: &mut Cx<Self>, h: Hit, part: f32, done: bool) {
        let (Hit::EDial(i), Some(e)) = (h, &mut self.editor) else { return };
        let i = i as usize;
        let (lo, hi, step) = DIAL_RANGE[i];
        let v = if part.is_nan() { 0.0 } else { lo + (((hi - lo) * part.clamp(0.0, 1.0)) / step).round() * step };
        let changed = e.recipe.dials[i] != v;
        e.dials[i].set(v);
        e.recipe.dials[i] = v;
        if done {
            self.edited(cx);
        } else if let Some(th) = self.thumbs.as_mut().filter(|_| changed) {
            e.request_render(th);
        }
    }

    fn photo_press(&mut self, cx: &mut Cx<Self>, h: Hit) {
        match h {
            Hit::VPrev => self.viewer_step(cx, -1),
            Hit::VNext => self.viewer_step(cx, 1),
            Hit::VPlay => self.viewer_act(cx, Act::Play),
            Hit::Bar(BarId::Editor, a) => self.editor_act(cx, a),
            Hit::Bar(BarId::Viewer, a) => self.face_act(cx, a),
            Hit::Board(Bd::Ratio(i)) => self.set_ratio(cx, i as usize),
            Hit::Board(Bd::Look(i)) => {
                if let Some(e) = &mut self.editor {
                    e.recipe.dials = LOOKS[i as usize].1;
                    e.sync_dials();
                    self.edited(cx);
                }
            }
            Hit::Board(Bd::InAlbum(i)) => {
                let (Some(a), Some(v), Some(f)) = (self.albums.get(i as usize).map(|a| a.id), &self.viewer, &self.face) else { return };
                let id = v.id;
                if !f.open.albums.contains(&a) {
                    self.add_to_album(cx, a, &[id]);
                } else if let Err(e) = store::album_remove(&self.db, USER, a, &[id]) {
                    self.fail("plugin.photos.toast.saveFailed", e);
                } else {
                    self.changed(cx, &[]);
                }
            }
            Hit::Board(Bd::NewAlbum) => {
                if let Some(id) = self.viewer.as_ref().map(|v| v.id) {
                    self.ask_prompt(cx, PromptFor::NewAlbum(vec![id]));
                }
            }
            Hit::Board(Bd::Here) => {
                let Some(i) = self.viewer.as_ref().and_then(|v| v.item.as_ref()) else { return };
                let filter = Filter { place_key: Some(i.place_key.clone()), ..Filter::default() };
                self.set_view(cx, View { kind: Kind::Results, title: i.place_label(), filter, prev: None }, true);
            }
            _ => {}
        }
    }

    // ---------- the widgets ----------

    /// `pic`: where the picture stands in the window.
    pub(crate) fn draw_photo(&mut self, o: &mut Open, id: &str, p: &mut Pen<Hit>, pic: R) {
        match id {
            "pic" => self.draw_pic(o, p, pic),
            "light" => self.draw_light(o, p),
            "crop" => self.draw_crop(p),
            "looks" => self.draw_looks(o, p),
            "place" => self.draw_place(o, p),
            _ => self.draw_within(o, p),
        }
    }

    /// The picture to paint and where: under its recipe, else as it is.
    fn shown(&mut self) -> Option<(Rc<Pixmap>, R)> {
        let (v, th) = (self.viewer.as_ref()?, self.thumbs.as_mut()?);
        let crop = self.editor.as_ref().filter(|e| e.mode == Mode::Crop);
        let to = crop.map_or(v.iv.dest(), |e| e.iv.dest());
        let fits = |pm: &Rc<Pixmap>| ((pm.width() as f32 / pm.height() as f32) / (to.2 / to.3.max(1.0)) - 1.0).abs() < 0.03;
        let made = self.editor.as_ref().filter(|e| !e.recipe.is_identity() || e.base.is_some() && crop.is_some());
        if let Some(pm) = made.and_then(|e| e.preview.clone()).filter(fits) {
            return Some((pm, to));
        }
        let want = v.want_box();
        let pm = th.full((v.id, v.version(), want.0, want.1)).or_else(|| th.full_any(v.id, v.version())).map(|f| f.0);
        pm.filter(fits).map(|pm| (pm, to))
    }

    fn draw_pic(&mut self, o: &mut Open, p: &mut Pen<Hit>, area: R) {
        let shown = self.shown();
        let Some(v) = &self.viewer else { return };
        // The top of what has grown puts it back.
        let top = if p.big { 46.0 } else { 0.0 };
        let name = v.item.as_ref().map(|i| i.name.clone()).unwrap_or_default();
        if !self.cropping() {
            p.hit((0.0, top, p.w, p.h - top), &name, false, Hit::VStage);
        }
        match &shown {
            Some((pm, to)) => {
                // What the picture leaves free has its own colors, soft and dim.
                if to.2 < area.2 - 2.0 || to.3 < area.3 - 2.0 {
                    if o.glow.as_ref().is_none_or(|g| g.0 != v.id) {
                        o.glow = glow(pm).map(|g| (v.id, g));
                    }
                    if let Some((_, g)) = &o.glow {
                        let k = (p.w / g.width() as f32).max(p.h / g.height() as f32);
                        let (w, h) = (g.width() as f32 * k, g.height() as f32 * k);
                        paint_scaled(p.cv, g.as_ref().as_ref(), ((p.w - w) / 2.0, (p.h - h) / 2.0, w, h), (0.0, 0.0, p.w, p.h), Quality::Fast);
                        lite_ui::canvas::fill_rect(p.cv, 0.0, 0.0, p.w, p.h, lite_ui::rgba(8, 9, 12, 0.5));
                    }
                }
                let moves = v.settle_at.is_some() || self.face.as_ref().is_some_and(|f| f.open.held.is_some() && f.open.moved);
                let q = if moves { Quality::Fast } else { Quality::Best };
                p.window(|cv, _| paint_scaled(cv, pm.as_ref().as_ref(), *to, area, q));
            }
            None => {
                if self.thumbs.as_ref().is_some_and(|t| t.full_failed.contains(&v.id)) {
                    icon::draw(p.cv, if v.video { "ui/video" } else { "ui/image" }, p.w / 2.0, p.h / 2.0, 40.0, p.skin.muted);
                }
            }
        }
        if let Some(e) = self.editor.as_ref().filter(|e| e.mode == Mode::Crop) {
            let mut hits = Vec::new();
            p.window(|cv, _| crate::editor::paint_frame(e, cv, &mut hits));
            for (r, h) in hits {
                let r = units(p, area, r);
                p.hit(r, t("plugin.image.mode.crop"), false, h);
            }
            return;
        }
        shade_down(p.cv, (0.0, p.h - 96.0, p.w, 96.0), 0.0, 0.0, Color::BLACK, 0.72, 1.0);
        let base = baseline(p.h - 42.0, 24.0, 17.0);
        let day = model::taken_label(v.ts, true);
        let place = v.item.as_ref().map(|i| i.place_label()).unwrap_or_default();
        let count = format!("{} / {}", v.index + 1, v.total);
        let (left, right) = if place.is_empty() { (day, count) } else { (place, day) };
        let room = p.text.width(&right, 15.0, Weight::Regular).min(p.w * 0.5);
        p.text.draw_fit(p.cv, &left, 20.0, base, 17.0, Weight::Medium, Color::WHITE, p.w - 52.0 - room);
        let right = p.text.fit(&right, 15.0, Weight::Regular, room + 1.0);
        p.text.draw_right(p.cv, &right, p.w - 20.0, base, 15.0, Weight::Regular, lite_ui::loom::hex(0xe2dfd9));
        let own = on_picture(p);
        if v.video {
            p.round_at((p.w / 2.0, p.h / 2.0), 34.0, Mark::Play, t("plugin.photos.action.play"), Hit::VPlay);
        }
        if !v.slideshow {
            let cy = p.h / 2.0;
            if v.index > 0 {
                p.round_at((36.0, cy), 18.0, Mark::Icon("ui/chevron-left"), t("plugin.photos.viewer.prev"), Hit::VPrev);
            }
            if v.index + 1 < v.total {
                p.round_at((p.w - 36.0, cy), 18.0, Mark::Icon("ui/chevron-right"), t("plugin.photos.viewer.next"), Hit::VNext);
            }
        }
        if p.big || v.trashed() || v.slideshow || !v.loose.is_empty() {
            let mut x = p.w - 36.0;
            for a in v.actions().iter().filter(|a| !a.disabled && a.id != Act::Edit).rev() {
                let on = p.skin;
                if a.active {
                    (p.skin.accent, p.skin.on) = (own.accent, own.on);
                }
                p.round_at((x, 32.0), 18.0, Mark::Icon(a.id.icon()), a.label, Hit::Bar(BarId::Viewer, a.id));
                p.skin = on;
                x -= 43.0;
            }
        }
        p.skin = own;
    }

    fn draw_light(&mut self, o: &Open, p: &mut Pen<Hit>) {
        let Some(e) = &self.editor else { return };
        p.title(t("plugin.image.dock.adjust"), "");
        let list: Vec<usize> = if p.big { (0..8).collect() } else { FEW.to_vec() };
        let foot = if p.big { 46.0 } else { 0.0 };
        let tall = list.len() as f32 * 45.0 + foot + p.pad * 0.6;
        // The light of the picture has what the sliders leave.
        let high = p.h - p.y - tall - 14.0;
        if high > 26.0 {
            let (x, y, w) = (p.pad, p.y + 6.0, p.inner());
            let base = y + high;
            let mut b = PathBuilder::new();
            b.move_to(x, base);
            for (i, v) in o.light.iter().enumerate() {
                b.line_to(x + w * i as f32 / (BINS - 1) as f32, base - v * high);
            }
            b.line_to(x + w, base);
            b.close();
            if let Some(path) = b.finish() {
                p.cv.fill_path(&path, &lite_ui::canvas::paint(fade(p.skin.accent, 0.5)), FillRule::Winding, Transform::identity(), None);
            }
            p.y = base + 14.0;
        }
        for i in list {
            let v = e.recipe.dials[i];
            let (lo, hi, _) = DIAL_RANGE[i];
            p.slider(dial_label(i), &if v == 0.0 { "0".into() } else { dial_value(i, v) }, (v - lo) / (hi - lo), Hit::EDial(i as u8));
        }
        if p.big {
            self.draw_keep(p);
        }
    }

    /// The copy of the changed photo, and the way back to the original.
    fn draw_keep(&self, p: &mut Pen<Hit>) {
        let Some(e) = &self.editor else { return };
        if e.saving.is_none() {
            p.button(Act::SaveCopy.label(), true, Hit::Bar(BarId::Editor, Act::SaveCopy));
        }
        if !e.recipe.is_identity() {
            let own = p.skin;
            (p.skin.accent, p.skin.on) = (own.line, own.ink);
            p.button(Act::Revert.label(), false, Hit::Bar(BarId::Editor, Act::Revert));
            p.skin = own;
        }
    }

    fn draw_crop(&mut self, p: &mut Pen<Hit>) {
        let Some(e) = &self.editor else { return };
        p.title(t("plugin.image.mode.crop"), "");
        let (whole, now) = (e.recipe.crop.is_full(), e.ratio);
        let on = |i: usize| if whole { i == 1 } else { i == now };
        let list: Vec<usize> = if p.big { (0..RATIOS.len()).collect() } else { SHAPES.to_vec() };
        let names: Vec<(usize, String)> = list.into_iter().map(|i| (i, ratio_label(i))).collect();
        if !p.big {
            let v: Vec<(&str, bool, Hit)> = names.iter().map(|(i, s)| (s.as_str(), on(*i), Hit::Board(Bd::Ratio(*i as u8)))).collect();
            return p.chips(&v, true);
        }
        for (i, s) in &names {
            p.choice(s, "", on(*i), Hit::Board(Bd::Ratio(*i as u8)));
        }
        p.y += 26.0;
        let own = p.skin;
        (p.skin.accent, p.skin.on) = (own.line, own.ink);
        for (k, a) in [Act::RotateLeft, Act::RotateRight, Act::FlipH, Act::FlipV].into_iter().enumerate() {
            p.round_at((p.pad + 21.0 + k as f32 * 52.0, p.y + 8.0), 21.0, Mark::Icon(a.icon()), a.label(), Hit::Bar(BarId::Editor, a));
        }
        p.skin = own;
        self.draw_keep(p);
    }

    /// The looks: the picture itself under each.
    fn draw_looks(&mut self, o: &mut Open, p: &mut Pen<Hit>) {
        let Some(e) = &self.editor else { return };
        let on = look_of(&e.recipe);
        p.title(t("plugin.image.dock.looks"), on.map_or("", |i| t(LOOKS[i].0)));
        let (cols, n, gap, name) = if p.big { (2, 6, 12.0, 26.0) } else { (4, 4, 8.0, 0.0) };
        let rows = n / cols;
        let w = (p.inner() - gap * (cols - 1) as f32) / cols as f32;
        let room = p.h - p.y - p.pad * 0.9 - 6.0;
        let h = ((room - gap * (rows - 1) as f32) / rows as f32 - name).min(w * if p.big { 0.8 } else { 1.6 });
        if h < 12.0 {
            return;
        }
        // In the pixels of the screen, made once for a photo and a size.
        let s = p.cv.scale();
        let px = ((w * s).round() as u32, (h * s).round() as u32);
        let key = (e.item.id, e.src.rotation as u64 ^ (e.src.mtime as u64) << 9, px.0, px.1);
        if o.looks_of != key || o.looks.len() < n {
            let Some(base) = &e.base else { return };
            o.looks.clear();
            o.looks_of = key;
            if let Some(small) = small(base, px) {
                for l in &LOOKS[..n] {
                    let mut img = small.clone();
                    edit::tone(&mut img, &l.1, 1.0);
                    if let Some(mut pm) = crate::thumbs::to_pixmap(img) {
                        round_corners(&mut pm, 10.0 * s);
                        o.looks.push(Rc::new(pm));
                    }
                }
            }
        }
        let top = p.y + 6.0;
        for (i, pm) in o.looks.iter().enumerate().take(n) {
            let (x, y) = (p.pad + (i % cols) as f32 * (w + gap), top + (i / cols) as f32 * (h + name + gap));
            let r = (x, y, w, h);
            if on == Some(i) {
                fill_rrect(p.cv, x - 3.0, y - 3.0, w + 6.0, h + 6.0, 13.0, p.skin.accent);
                fill_rrect(p.cv, x - 1.0, y - 1.0, w + 2.0, h + 2.0, 11.0, p.skin.ground);
            }
            paint_scaled(p.cv, pm.as_ref().as_ref(), r, r, Quality::Best);
            let label = t(LOOKS[i].0);
            if name > 0.0 {
                let ink = if on == Some(i) { p.skin.ink } else { p.skin.muted };
                let s = p.text.fit(label, 15.0, Weight::Regular, w);
                p.text.draw(p.cv, &s, x + 2.0, baseline(y + h + 3.0, 24.0, 15.0), 15.0, Weight::Regular, ink);
            }
            p.hit((x, y, w, h + name), label, on == Some(i), Hit::Board(Bd::Look(i as u8)));
        }
    }

    fn draw_place(&mut self, o: &Open, p: &mut Pen<Hit>) {
        let Some(v) = &self.viewer else { return };
        let Some(it) = &v.item else { return };
        let place = it.place_label();
        if p.big {
            heading(p, t("plugin.photos.viewer.info"), "", &[]);
            let (r, ink) = (v.lay.info, p.skin.ink);
            p.window(|cv, text| clipped(cv, r, |cv| v.kv.paint(cv, text, r.0, r.1, r.2, |_| 0.0, |_| ink)));
            if o.here > 1 {
                p.button(&format!("{}: {}", t("plugin.photos.places.here"), o.here), false, Hit::Board(Bd::Here));
            }
            return;
        }
        if place.is_empty() {
            p.title(t("plugin.photos.info.taken"), &model::wall(v.ts).format("%H:%M").to_string());
            p.number(&model::day_label(model::wall(v.ts).date()));
            let (w, h) = it.shown_size();
            let camera = it.camera();
            p.foot(&if camera.is_empty() { format!("{w} \u{00d7} {h}") } else { camera }, 0.0);
            return;
        }
        p.title(t("plugin.photos.info.place"), "");
        p.number(place.split(',').next().unwrap_or_default());
        if o.here > 1 {
            p.foot(&format!("{}: {}", t("plugin.photos.places.here"), o.here), 0.0);
        } else {
            p.foot(&model::taken_label(v.ts, false), 0.0);
        }
    }

    fn draw_within(&mut self, o: &Open, p: &mut Pen<Hit>) {
        let fav = self.viewer.as_ref().and_then(|v| v.item.as_ref()).is_some_and(|i| i.favorite);
        let gone = self.viewer.as_ref().is_some_and(|v| v.trashed());
        p.title(t("plugin.photos.section.albums"), &if o.albums.is_empty() { String::new() } else { o.albums.len().to_string() });
        if gone {
            return;
        }
        p.choice(t("plugin.photos.section.favorites"), "", fav, Hit::Bar(BarId::Viewer, if fav { Act::Unfavorite } else { Act::Favorite }));
        let foot = if p.big { 50.0 } else { 0.0 };
        let room = ((p.h - p.pad * 0.6 - foot - p.y) / 32.0).max(0.0) as usize;
        if self.albums.is_empty() && !p.big {
            return p.chips(&[(t("plugin.photos.album.new"), false, Hit::Board(Bd::NewAlbum))], true);
        }
        // Those it is in come first where there is no room for all.
        let mut list: Vec<usize> = (0..self.albums.len()).collect();
        if list.len() > room {
            list.sort_by_key(|i| !o.albums.contains(&self.albums[*i].id));
        }
        for i in list.into_iter().take(room) {
            let a = &self.albums[i];
            p.choice(&a.name, &a.count.to_string(), o.albums.contains(&a.id), Hit::Board(Bd::InAlbum(i as u16)));
        }
        if p.big {
            p.button(t("plugin.photos.album.new"), false, Hit::Board(Bd::NewAlbum));
            if self.albums.len() > room {
                let own = p.skin;
                (p.skin.accent, p.skin.on) = (own.line, own.ink);
                p.button(Act::AddToAlbum.label(), true, Hit::Bar(BarId::Viewer, Act::AddToAlbum));
                p.skin = own;
            }
        }
    }
}

/// The colors of a picture and nothing of its shapes.
fn glow(pm: &Pixmap) -> Option<Rc<Pixmap>> {
    let img = image::RgbaImage::from_raw(pm.width(), pm.height(), pm.data().to_vec())?;
    let k = 96.0 / pm.width().max(pm.height()) as f32;
    let side = |v: u32| ((v as f32 * k) as u32).max(4);
    let mut img = image::imageops::thumbnail(&img, side(pm.width()), side(pm.height()));
    edit::box_blur(&mut img, 9);
    crate::thumbs::to_pixmap(img).map(Rc::new)
}

/// The middle of a picture in `w` by `h`, for the looks.
fn small(base: &image::RgbaImage, (w, h): (u32, u32)) -> Option<image::RgbaImage> {
    let (w, h) = (w.max(1), h.max(1));
    let (sw, sh) = base.dimensions();
    let k = (sw as f32 / w as f32).min(sh as f32 / h as f32);
    let (cw, ch) = (((w as f32 * k) as u32).clamp(1, sw), ((h as f32 * k) as u32).clamp(1, sh));
    let cut = image::imageops::crop_imm(base, (sw - cw) / 2, (sh - ch) / 2, cw, ch);
    Some(image::imageops::thumbnail(&*cut, w, h))
}
