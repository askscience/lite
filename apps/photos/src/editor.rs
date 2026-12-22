//! The photo editor (LiteAura's Image editor as the Photos viewer opens it):
//! the photo on a dark stage, a bar with Undo, Redo, Revert and Save a
//! Copy, and a dock with two modes: Adjust (eight dials: brightness,
//! contrast, exposure, vibrance, saturation, blur, sharpen, vignette) and
//! Crop (aspect ratios, a frame with corner handles, quarter turns and
//! flips).
//!
//! Nothing is written to the photo: the edit is a recipe
//! (`lite_photos_core::edit::Recipe`) kept per photo in the store, so it
//! reopens as it was left, and "Save a copy" renders it on the full-size
//! original into a new file. The preview is the recipe rendered on a
//! screen-sized decode, in the pictures thread (only the latest is made).

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use image::RgbaImage;
use lite_photos_core::edit::{Crop, Recipe, DIAL_ORDER, DIAL_RANGE, RATIOS};
use lite_photos_core::store::Item;
use lite_photos_core::thumbs::Source;
use lite_ui::app::{Cx, Pointer, BTN_LEFT};
use lite_ui::button::{icon_button, tool_button};
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::compact::{Action, Toolbar};
use lite_ui::dial::{self, Dial};
use lite_ui::geom::inside;
use lite_ui::imageview::{paint_scaled, ImageView, Quality};
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{icon, icons, keys::code, rgba, theme, widgets, Canvas, Key, Text, Weight, R};

use crate::thumbs::Thumbs;
use crate::{t, Act, BarId, Hit, Photos};

const BAR_H: f32 = 52.0;
const TABS_H: f32 = 32.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Adjust,
    Crop,
}

#[derive(Default, Debug, Clone)]
pub struct ELay {
    pub bar: R,
    pub back: R,
    pub stage: R,
    pub dock: R,
    pub tabs: R,
    pub dials: Vec<R>,
    pub ratio: R,
    pub tools: Vec<R>,
}

/// A drag of the crop frame: a corner (0 top left, clockwise) or the whole (4).
#[derive(Clone, Copy, Debug)]
pub struct CropDrag {
    pub handle: u8,
    pub start: (f32, f32),
    pub crop: Crop,
}

pub struct Editor {
    pub item: Item,
    pub src: Source,
    pub recipe: Recipe,
    pub undo: Vec<Recipe>,
    pub redo: Vec<Recipe>,
    pub mode: Mode,
    pub dials: [Dial; 8],
    /// The dial being dragged.
    pub active: Option<usize>,
    pub base: Option<Arc<RgbaImage>>,
    /// Generation of the base decode asked for.
    pub gen: u64,
    pub render_gen: u64,
    pub shown_gen: u64,
    pub preview: Option<Rc<Pixmap>>,
    pub iv: ImageView,
    pub ratio: usize,
    pub drag: Option<CropDrag>,
    pub bar: Toolbar<Act>,
    pub lay: ELay,
    pub saving: Option<Receiver<Result<PathBuf, String>>>,
    pub last_click: Option<(std::time::Instant, usize)>,
}

impl Editor {
    pub fn new(item: Item, src: Source, recipe: Recipe) -> Editor {
        let dials = std::array::from_fn(|i| {
            let (lo, hi, step) = DIAL_RANGE[i];
            let mut d = Dial::new(lo, hi, step, 0.0);
            d.set(recipe.dials[i]);
            d
        });
        let mut bar = Toolbar::new(lite_ui::compact::Align::End);
        bar.icon_w = 38.0;
        bar.icon_size = 19.0;
        let mut iv = ImageView::default();
        iv.upscale = true;
        Editor {
            item,
            src,
            recipe,
            undo: Vec::new(),
            redo: Vec::new(),
            mode: Mode::Adjust,
            dials,
            active: None,
            base: None,
            gen: 0,
            render_gen: 0,
            shown_gen: 0,
            preview: None,
            iv,
            ratio: 0,
            drag: None,
            bar,
            lay: ELay::default(),
            saving: None,
            last_click: None,
        }
    }

    pub fn actions(&self) -> Vec<Action<'static, Act>> {
        let ic = |a: Act| Action::icon(a, icons::more, a.label());
        vec![
            ic(Act::Undo).disabled(self.undo.is_empty()),
            ic(Act::Redo).disabled(self.redo.is_empty()),
            ic(Act::Revert).disabled(self.recipe.is_identity()),
            ic(Act::SaveCopy).disabled(self.saving.is_some()).keep(),
        ]
    }

    /// The box the base picture is decoded for: the stage.
    pub fn base_box(&self) -> (u32, u32) {
        (self.lay.stage.2.max(64.0) as u32, self.lay.stage.3.max(64.0) as u32)
    }

    pub fn layout(&mut self, text: &Text, w: f32, h: f32) {
        let compact = lite_ui::compact::is_compact(w);
        let dial_rows = if w >= 8.0 * dial::W + 7.0 * 10.0 + 32.0 { 1.0 } else { 2.0 };
        let dock_h = 12.0 + TABS_H + 10.0 + dial_rows * dial::H + 12.0;
        let bar = (0.0, 0.0, w, BAR_H);
        let dock = (0.0, (h - dock_h).max(BAR_H), w, dock_h);
        let stage = (0.0, BAR_H, w, (dock.1 - BAR_H).max(1.0));
        let tabs_w = 240.0_f32.min(w - 32.0);
        let tabs = (((w - tabs_w) / 2.0).round(), dock.1 + 12.0, tabs_w, TABS_H);
        // Dials, centred, in one or two rows.
        let per_row = if dial_rows > 1.0 { 4 } else { 8 };
        let row_w = per_row as f32 * dial::W + (per_row - 1) as f32 * 10.0;
        let mut dials = Vec::new();
        for i in 0..8 {
            let (r, c) = (i / per_row, i % per_row);
            dials.push((((w - row_w) / 2.0).round() + c as f32 * (dial::W + 10.0), tabs.1 + TABS_H + 10.0 + r as f32 * dial::H, dial::W, dial::H));
        }
        // Crop: the aspect ratio, then the turn and flip tools, on one line.
        let tools_w = 4.0 * 36.0 + 3.0 * 4.0;
        let ratio_w = (w - 32.0 - tools_w - 16.0).clamp(80.0, 200.0);
        let x = ((w - ratio_w - 16.0 - tools_w) / 2.0).max(8.0).round();
        let y = tabs.1 + TABS_H + 14.0;
        let ratio = (x, y, ratio_w, 36.0);
        let tools = (0..4).map(|i| (x + ratio_w + 16.0 + i as f32 * 40.0, y, 36.0, 36.0)).collect();
        self.lay = ELay { bar, back: (lite_ui::chrome::INSET - 6.0, 7.0, 38.0, 38.0), stage, dock, tabs, dials, ratio, tools };
        let pad = if compact { 8.0 } else { 24.0 };
        let mut view = (stage.0 + pad, stage.1 + pad, stage.2 - 2.0 * pad, stage.3 - 2.0 * pad);
        if self.mode == Mode::Crop {
            // Room for the handles.
            view = (view.0 + 8.0, view.1 + 8.0, view.2 - 16.0, view.3 - 16.0);
        }
        self.iv.layout(view);
        let acts = self.actions();
        let left = lite_ui::chrome::INSET + 36.0 + 100.0;
        self.bar.layout(text, &acts, (left, 7.0, (w - 8.0 - left).max(0.0), 38.0), compact);
    }

    pub fn set_base(&mut self, img: Option<Arc<RgbaImage>>) {
        self.base = img;
    }

    /// The recipe the preview shows: in Crop mode the whole picture (the frame is drawn over it).
    fn shown_recipe(&self) -> Recipe {
        let mut r = self.recipe.clone();
        if self.mode == Mode::Crop {
            r.crop = Crop::FULL;
        }
        r
    }

    pub fn request_render(&mut self, th: &mut Thumbs) {
        let Some(base) = &self.base else { return };
        self.render_gen += 1;
        let (ow, _) = self.original_size();
        let scale = base.width() as f32 / ow.max(1) as f32;
        th.want_render(self.render_gen, base.clone(), self.shown_recipe(), scale);
    }

    pub fn set_preview(&mut self, pm: Pixmap) {
        self.iv.set_source(pm.width(), pm.height());
        self.preview = Some(Rc::new(pm));
    }

    /// The original's size as shown (orientation applied, before the recipe).
    pub fn original_size(&self) -> (u32, u32) {
        let (w, h) = self.item.shown_size();
        (w.max(1) as u32, h.max(1) as u32)
    }

    /// The picture's size after the turns (the crop's frame of reference).
    pub fn turned_size(&self) -> (u32, u32) {
        let (w, h) = self.original_size();
        if self.recipe.turns % 2 == 1 {
            (h, w)
        } else {
            (w, h)
        }
    }

    pub fn push_undo(&mut self) {
        self.undo.push(self.recipe.clone());
        if self.undo.len() > 50 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn sync_dials(&mut self) {
        for (i, d) in self.dials.iter_mut().enumerate() {
            d.set(self.recipe.dials[i]);
        }
    }

    /// The crop frame on screen (Crop mode).
    pub fn crop_rect(&self) -> R {
        let d = self.iv.dest();
        let c = self.recipe.crop;
        (d.0 + c.x * d.2, d.1 + c.y * d.3, c.w * d.2, c.h * d.3)
    }

    /// The aspect ratio the chosen chip holds (pixels, width over height).
    fn ratio_value(&self) -> Option<f32> {
        match RATIOS[self.ratio].1 {
            r if r > 0.0 => Some(r),
            r if r < 0.0 => {
                let (w, h) = self.original_size();
                let (w, h) = if self.recipe.turns % 2 == 1 { (h, w) } else { (w, h) };
                Some(w as f32 / h as f32)
            }
            _ => None,
        }
    }

    /// Moves the dragged handle to the pointer at (`x`, `y`).
    fn drag_crop(&mut self, x: f32, y: f32) -> bool {
        let Some(dr) = self.drag else { return false };
        let d = self.iv.dest();
        if d.2 < 1.0 || d.3 < 1.0 {
            return false;
        }
        let (dx, dy) = ((x - dr.start.0) / d.2, (y - dr.start.1) / d.3);
        let c0 = dr.crop;
        let min = 0.05;
        let mut c = c0;
        if dr.handle == 4 {
            c.x = (c0.x + dx).clamp(0.0, 1.0 - c0.w);
            c.y = (c0.y + dy).clamp(0.0, 1.0 - c0.h);
        } else {
            // The opposite corner stays.
            let (ax, ay) = match dr.handle {
                0 => (c0.x + c0.w, c0.y + c0.h),
                1 => (c0.x, c0.y + c0.h),
                2 => (c0.x, c0.y),
                _ => (c0.x + c0.w, c0.y),
            };
            let (mut px, mut py) = match dr.handle {
                0 => (c0.x + dx, c0.y + dy),
                1 => (c0.x + c0.w + dx, c0.y + dy),
                2 => (c0.x + c0.w + dx, c0.y + c0.h + dy),
                _ => (c0.x + dx, c0.y + c0.h + dy),
            };
            px = px.clamp(0.0, 1.0);
            py = py.clamp(0.0, 1.0);
            let mut w = (px - ax).abs().max(min);
            let mut h = (py - ay).abs().max(min);
            if let Some(r) = self.ratio_value() {
                // In fractions: w * W / (h * H) = r.
                let (tw, th) = self.turned_size();
                let k = r * th as f32 / tw as f32;
                if w / h > k {
                    w = h * k;
                } else {
                    h = w / k;
                }
                let room_x = if px < ax { ax } else { 1.0 - ax };
                let room_y = if py < ay { ay } else { 1.0 - ay };
                if w > room_x {
                    w = room_x;
                    h = w / k;
                }
                if h > room_y {
                    h = room_y;
                    w = h * k;
                }
            }
            let x0 = if px < ax { ax - w } else { ax };
            let y0 = if py < ay { ay - h } else { ay };
            c = Crop { x: x0, y: y0, w, h };
        }
        let c = c.clamped();
        if c != self.recipe.crop {
            self.recipe.crop = c;
            return true;
        }
        false
    }
}

fn ratio_label(i: usize) -> String {
    match RATIOS[i].0 {
        "free" => t("plugin.image.crop.free").to_string(),
        "original" => t("plugin.image.crop.original").to_string(),
        "1:1" => t("plugin.image.crop.square").to_string(),
        other => other.to_string(),
    }
}

fn dial_label(i: usize) -> &'static str {
    t(match DIAL_ORDER[i] {
        "brightness" => "plugin.image.dial.brightness",
        "contrast" => "plugin.image.dial.contrast",
        "exposure" => "plugin.image.dial.exposure",
        "vibrance" => "plugin.image.dial.vibrance",
        "saturation" => "plugin.image.dial.saturation",
        "blur" => "plugin.image.dial.blur",
        "sharpen" => "plugin.image.dial.sharpen",
        _ => "plugin.image.dial.vignette",
    })
}

fn dial_value(i: usize, v: f32) -> String {
    if DIAL_RANGE[i].2 < 1.0 {
        format!("{v:+.2}")
    } else if DIAL_RANGE[i].0 < 0.0 {
        format!("{:+}", v.round() as i32)
    } else {
        format!("{}", v.round() as i32)
    }
}

const TOOLS: [Act; 4] = [Act::RotateLeft, Act::RotateRight, Act::FlipH, Act::FlipV];

impl Photos {
    /// The recipe changed: a new preview.
    fn edited(&mut self, cx: &mut Cx<Self>) {
        let Some(e) = &mut self.editor else { return };
        if let Some(th) = &mut self.thumbs {
            e.request_render(th);
        }
        let (w, h) = (self.w, self.h);
        e.layout(&self.text, w, h);
        cx.mark(self.id);
    }

    pub fn editor_act(&mut self, cx: &mut Cx<Self>, a: Act) {
        let Some(e) = &mut self.editor else { return };
        match a {
            Act::Undo => {
                let Some(r) = e.undo.pop() else { return };
                e.redo.push(std::mem::replace(&mut e.recipe, r));
                e.sync_dials();
            }
            Act::Redo => {
                let Some(r) = e.redo.pop() else { return };
                e.undo.push(std::mem::replace(&mut e.recipe, r));
                e.sync_dials();
            }
            Act::Revert => {
                if e.recipe.is_identity() {
                    return;
                }
                e.push_undo();
                e.recipe = Recipe::default();
                e.ratio = 0;
                e.sync_dials();
            }
            Act::SaveCopy => return self.ask_save_copy(cx),
            Act::RotateLeft | Act::RotateRight => {
                e.push_undo();
                e.recipe.turn(if a == Act::RotateLeft { -1 } else { 1 });
            }
            Act::FlipH | Act::FlipV => {
                e.push_undo();
                e.recipe.flip(a == Act::FlipH);
            }
            _ => return,
        }
        self.edited(cx);
    }

    pub fn set_mode(&mut self, cx: &mut Cx<Self>, mode: Mode) {
        let Some(e) = &mut self.editor else { return };
        if e.mode == mode {
            return;
        }
        e.mode = mode;
        self.edited(cx);
    }

    pub fn set_ratio(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(e) = &mut self.editor else { return };
        e.ratio = i.min(RATIOS.len() - 1);
        if let Some(r) = e.ratio_value() {
            e.push_undo();
            let (tw, th) = e.turned_size();
            e.recipe.crop = Crop::centred(r, tw, th);
        }
        self.edited(cx);
    }

    pub fn editor_hit(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32, y: f32) {
        match h {
            Hit::Back => self.close_editor(cx),
            Hit::Act(BarId::Editor, a) => self.editor_act(cx, a),
            Hit::More(BarId::Editor) => {
                let Some(e) = &self.editor else { return };
                let acts = e.actions();
                let anchor = e.bar.more.unwrap_or((x, y, 1.0, 1.0));
                let entries = e.bar.folded.iter().filter_map(|id| acts.iter().find(|a| a.id == *id)).map(|a| lite_ui::menu::Entry::Item(lite_ui::menu::Item::new(a.id as u32, a.label, a.id.icon()).disabled(a.disabled))).collect();
                let m = lite_ui::menu::ContextMenu::open(&self.text, entries, anchor, (self.w, self.h));
                self.menu = Some((m, crate::MenuFor::Folded(BarId::Editor)));
                cx.mark(self.id);
            }
            Hit::EMode(m) => self.set_mode(cx, if m == 0 { Mode::Adjust } else { Mode::Crop }),
            Hit::ERatio => {
                let Some(e) = &self.editor else { return };
                let entries = (0..RATIOS.len()).map(|i| lite_ui::menu::Entry::Item(lite_ui::menu::Item { id: i as u32, label: ratio_label(i), checked: i == e.ratio, ..Default::default() })).collect();
                let m = lite_ui::menu::ContextMenu::open(&self.text, entries, e.lay.ratio, (self.w, self.h));
                self.menu = Some((m, crate::MenuFor::Ratio));
                cx.mark(self.id);
            }
            Hit::EDial(i) => {
                let Some(e) = &mut self.editor else { return };
                let i = i as usize;
                let now = std::time::Instant::now();
                let double = e.last_click.is_some_and(|(t, j)| j == i && now.duration_since(t) < crate::DOUBLE_CLICK);
                e.last_click = Some((now, i));
                e.push_undo();
                if double {
                    e.dials[i].reset();
                    e.recipe.dials[i] = e.dials[i].value();
                    e.last_click = None;
                    self.edited(cx);
                } else {
                    e.dials[i].press(y);
                    e.active = Some(i);
                }
            }
            Hit::EHandle(k) => {
                let Some(e) = &mut self.editor else { return };
                e.push_undo();
                e.drag = Some(CropDrag { handle: k, start: (x, y), crop: e.recipe.crop });
            }
            _ => {}
        }
    }

    pub fn editor_pointer(&mut self, cx: &mut Cx<Self>, ev: &Pointer) -> bool {
        let shift = cx.modifiers().1;
        let Some(e) = &mut self.editor else { return false };
        match *ev {
            Pointer::Motion { x, y } => {
                if let Some(i) = e.active {
                    if e.dials[i].drag(y, shift) {
                        e.recipe.dials[i] = e.dials[i].value();
                        let r = e.lay.dials[i];
                        if let Some(th) = &mut self.thumbs {
                            e.request_render(th);
                        }
                        cx.mark_area(self.id, r);
                    }
                    return true;
                }
                if e.drag.is_some() {
                    if e.drag_crop(x, y) {
                        cx.mark_area(self.id, e.lay.stage);
                    }
                    return true;
                }
            }
            Pointer::Release { button: BTN_LEFT, .. } => {
                if let Some(i) = e.active.take() {
                    e.dials[i].release();
                    if e.undo.last() == Some(&e.recipe) {
                        e.undo.pop();
                    }
                    self.edited(cx);
                    return true;
                }
                if e.drag.take().is_some() {
                    if e.undo.last() == Some(&e.recipe) {
                        e.undo.pop();
                    }
                    self.edited(cx);
                    return true;
                }
            }
            Pointer::Scroll { dy, .. } => {
                let (x, y) = self.pointer;
                if let Some(i) = e.lay.dials.iter().position(|r| inside(*r, x, y)).filter(|_| e.mode == Mode::Adjust) {
                    let before = e.recipe.clone();
                    if e.dials[i].wheel(dy, shift) {
                        e.undo.push(before);
                        e.redo.clear();
                        e.recipe.dials[i] = e.dials[i].value();
                        self.edited(cx);
                    }
                    return true;
                }
            }
            _ => {}
        }
        false
    }

    pub fn editor_key(&mut self, cx: &mut Cx<Self>, k: Key) -> bool {
        if self.editor.is_none() {
            return false;
        }
        match (k.code, k.letter.map(|c| c.to_ascii_lowercase())) {
            (code::ESC, _) => self.close_editor(cx),
            (_, Some('z')) if k.ctrl && k.shift => self.editor_act(cx, Act::Redo),
            (_, Some('z')) if k.ctrl => self.editor_act(cx, Act::Undo),
            (_, Some('y')) if k.ctrl => self.editor_act(cx, Act::Redo),
            (_, Some('s')) if k.ctrl => self.editor_act(cx, Act::SaveCopy),
            _ => return false,
        }
        true
    }
}

// ---------- painting ----------

pub fn paint(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let Some(e) = &p.editor else { return };
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let (w, h) = (p.w, p.h);
    let lay = &e.lay;
    fill_rect(cv, 0.0, 0.0, w, h, th.color("palette.panel"));
    hits.push(((0.0, 0.0, w, h), Hit::Modal));
    // The bar.
    let b = lay.bar;
    if cv.visible(b.0, b.1, b.2, b.3) {
        fill_rect(cv, 0.0, BAR_H - 1.0, w, 1.0, th.color("control.separator"));
        hits.push((lay.back, Hit::Back));
        icon_button(cv, lay.back.0 + 19.0, lay.back.1 + 19.0, 38.0, p.fx.get(Hit::Back));
        icon::draw(cv, "ui/arrow-left", lay.back.0 + 19.0, lay.back.1 + 19.0, 19.0, muted);
        let tx = lay.back.0 + lay.back.2 + 4.0;
        let room = e.bar.placed.first().map(|pl| pl.rect.0).or(e.bar.more.map(|m| m.0)).unwrap_or(w) - tx - 8.0;
        p.text.draw_fit(cv, &e.item.name, tx, 31.0, 14.5, Weight::Medium, fg, room);
        let acts = e.actions();
        for pl in &e.bar.placed {
            hits.push((pl.rect, Hit::Act(BarId::Editor, pl.id)));
        }
        if let Some(r) = e.bar.more {
            hits.push((r, Hit::More(BarId::Editor)));
        }
        let fx = &p.fx;
        e.bar.paint_with(cv, &mut p.text, &acts, |a| fx.get(Hit::Act(BarId::Editor, a)), fx.get(Hit::More(BarId::Editor)), |cv, _, a, x, y, c| {
            icon::draw(cv, a.icon(), x, y, 19.0, c);
            true
        });
        if e.saving.is_some() {
            if let Some(r) = e.bar.rect_of(Act::SaveCopy) {
                lite_ui::feedback::spinner(cv, r.0 - 14.0, r.1 + r.3 / 2.0, 14.0, 0.0, muted);
            }
        }
    } else {
        lite_ui::geom::keep_hits(hits, &p.prev_hits, b);
    }
    // The stage.
    let st = lay.stage;
    if cv.visible(st.0, st.1, st.2, st.3) {
        fill_rect(cv, st.0, st.1, st.2, st.3, rgba(24, 24, 27, 1.0));
        hits.push((st, Hit::ECanvas));
        let pm = e.preview.clone().or_else(|| p.thumbs.as_ref().and_then(|t| t.any(e.item.id)));
        match pm {
            Some(pm) => {
                // A grid thumbnail is square: shown only until the preview comes.
                let mut iv = e.iv.clone();
                if e.preview.is_none() {
                    iv.set_source(pm.width(), pm.height());
                }
                paint_scaled(cv, pm.as_ref().as_ref(), iv.dest(), st, if e.active.is_some() { Quality::Fast } else { Quality::Best });
            }
            None => {
                icon::draw(cv, "ui/image", st.0 + st.2 / 2.0, st.1 + st.3 / 2.0, 28.0, rgba(255, 255, 255, 0.25));
            }
        }
        if e.mode == Mode::Crop && e.preview.is_some() {
            let d = e.iv.dest();
            // On whole pixels: the lines stay one pixel wide and sharp.
            let snap = |r: R| {
                let (x, y) = (r.0.round(), r.1.round());
                (x, y, (r.0 + r.2).round() - x, (r.1 + r.3).round() - y)
            };
            let (d, c) = (snap(d), snap(e.crop_rect()));
            let shade = rgba(0, 0, 0, 0.55);
            fill_rect(cv, d.0, d.1, d.2, c.1 - d.1, shade);
            fill_rect(cv, d.0, c.1 + c.3, d.2, d.1 + d.3 - c.1 - c.3, shade);
            fill_rect(cv, d.0, c.1, c.0 - d.0, c.3, shade);
            fill_rect(cv, c.0 + c.2, c.1, d.0 + d.2 - c.0 - c.2, c.3, shade);
            let line = rgba(255, 255, 255, 0.9);
            for (x, y, ww, hh) in [(c.0, c.1, c.2, 1.0), (c.0, c.1 + c.3 - 1.0, c.2, 1.0), (c.0, c.1, 1.0, c.3), (c.0 + c.2 - 1.0, c.1, 1.0, c.3)] {
                fill_rect(cv, x, y, ww, hh, line);
            }
            // The thirds.
            let thin = rgba(255, 255, 255, 0.35);
            for k in 1..3 {
                let f = k as f32 / 3.0;
                fill_rect(cv, (c.0 + c.2 * f).round(), c.1, 1.0, c.3, thin);
                fill_rect(cv, c.0, (c.1 + c.3 * f).round(), c.2, 1.0, thin);
            }
            hits.push((c, Hit::EHandle(4)));
            let corners = [(c.0, c.1), (c.0 + c.2, c.1), (c.0 + c.2, c.1 + c.3), (c.0, c.1 + c.3)];
            for (k, (x, y)) in corners.iter().enumerate() {
                let r = (x - 12.0, y - 12.0, 24.0, 24.0);
                hits.push((r, Hit::EHandle(k as u8)));
                fill_rrect(cv, x - 6.0, y - 6.0, 12.0, 12.0, 3.0, rgba(255, 255, 255, 1.0));
            }
        }
    } else {
        lite_ui::geom::keep_hits(hits, &p.prev_hits, st);
    }
    // The dock.
    let d = lay.dock;
    if cv.visible(d.0, d.1, d.2, d.3) {
        fill_rect(cv, d.0, d.1, d.2, 1.0, th.color("control.separator"));
        let labels = [t("plugin.image.dock.adjust"), t("plugin.image.mode.crop")];
        let fx = &p.fx;
        let segs = widgets::segmented(cv, &mut p.text, lay.tabs, &labels, if e.mode == Mode::Adjust { 0 } else { 1 }, |i| fx.get(Hit::EMode(i as u8)));
        for (i, r) in segs.into_iter().enumerate() {
            hits.push((r, Hit::EMode(i as u8)));
        }
        match e.mode {
            Mode::Adjust => {
                for (i, r) in lay.dials.iter().enumerate() {
                    hits.push((*r, Hit::EDial(i as u8)));
                    let v = e.dials[i].value();
                    dial::paint(cv, &mut p.text, *r, &e.dials[i], dial_label(i), &dial_value(i, v), fx.get(Hit::EDial(i as u8)));
                }
            }
            Mode::Crop => {
                hits.push((lay.ratio, Hit::ERatio));
                let open = matches!(p.menu, Some((_, crate::MenuFor::Ratio)));
                let (x, y) = lite_ui::menu::select_button(cv, &mut p.text, lay.ratio, &ratio_label(e.ratio), fx.get(Hit::ERatio), open);
                icons::chevron_down(cv, x, y, 16.0, muted);
                for (i, r) in lay.tools.iter().enumerate() {
                    let a = TOOLS[i];
                    hits.push((*r, Hit::Act(BarId::Editor, a)));
                    tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 36.0, icons::more, rgba(0, 0, 0, 0.0), fx.get(Hit::Act(BarId::Editor, a)));
                    icon::draw(cv, a.icon(), r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 19.0, muted);
                }
            }
        }
    } else {
        lite_ui::geom::keep_hits(hits, &p.prev_hits, d);
    }
}
