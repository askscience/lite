//! The host of a full-screen panel (launcher, quick panel, power menu, settings).
//!
//! An [`Overlay`] owns one overlay layer surface below the bar. It fades in and out:
//! by the compositor when it supports alpha-modifier (the picture is not redrawn while
//! it fades), otherwise by blending a cached picture of the panel each frame, slid
//! up a little. Hidden, the surface is unmapped and kept, so the next opening costs
//! no new buffers.
//!
//! The app paints its panel through [`Overlay::paint`], calls [`Overlay::tick`] from
//! its own tick and asks [`Overlay::animating`] for its surface.

use lite_ui::anim::{self, Anim, Ease};
use lite_ui::app::{App, Cx, Id, LayerSpec};
use lite_ui::canvas::{fill_rect, paint as solid};
use lite_ui::tint::Tint;
use lite_ui::tiny_skia::{Color, FilterQuality, Pattern, Pixmap, Rect, SpreadMode, Transform};
use lite_ui::{Canvas, R};

use crate::tone::Borrowed;
use crate::{bus, sway, theme::BAR_H};

pub struct Overlay {
    name: &'static str,
    /// The namespace of its layer.
    layer: &'static str,
    /// The surface, mapped or kept hidden.
    pub id: Option<Id>,
    shown: bool,
    closing: bool,
    /// 0 hidden, 1 shown.
    anim: Anim,
    /// The compositor does the fade.
    alpha: bool,
    /// The panel picture (without backdrop) while it fades on the CPU, and its area.
    cache: Option<(Pixmap, R)>,
    /// Theme key of the color that dims what is behind the panel.
    pub backdrop: &'static str,
    /// The tone of the window it opened over.
    tone: Borrowed,
}

/// The rows and columns of `pm` that hold anything (alpha > 0), as a rectangle.
pub fn opaque_area(pm: &Pixmap) -> R {
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let px = pm.pixels();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        let row = &px[y * w..(y + 1) * w];
        let Some(a) = row.iter().position(|p| p.alpha() != 0) else { continue };
        let b = row.iter().rposition(|p| p.alpha() != 0).unwrap_or(a);
        x0 = x0.min(a);
        x1 = x1.max(b + 1);
        y0 = y0.min(y);
        y1 = y1.max(y + 1);
    }
    if x1 <= x0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    (x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32)
}

impl Overlay {
    /// A hidden panel host for app `name` (its layer namespace too).
    pub fn new(name: &'static str, backdrop: &'static str) -> Overlay {
        Overlay { name, layer: name, id: None, shown: false, closing: false, anim: Anim::new(0.0), alpha: false, cache: None, backdrop, tone: Borrowed::default() }
    }

    /// On a layer of the namespace `layer` (its app has other surfaces).
    pub fn on(self, layer: &'static str) -> Overlay {
        Overlay { layer, ..self }
    }

    /// Open and not closing.
    pub fn is_open(&self) -> bool {
        self.shown && !self.closing
    }

    /// Whether `id` is this panel's surface while it is on screen.
    pub fn is(&self, id: Id) -> bool {
        self.shown && self.id == Some(id)
    }

    /// Shows the panel (fading in), or brings it back while it fades out.
    pub fn open<A: App>(&mut self, cx: &mut Cx<A>) {
        if self.is_open() {
            return;
        }
        let id = match self.id {
            Some(id) if cx.exists(id) => {
                if !self.shown {
                    // Mapping again: an initial commit, then a configure.
                    if let Some(w) = cx.win(id) {
                        w.ui.wl.commit();
                    }
                }
                id
            }
            _ => {
                let id = cx.create(LayerSpec::overlay(self.layer, BAR_H as i32));
                // Compositors with ext-background-effect: blur where the panel
                // paints, as SwayFX's layer_effects do (the whole surface; the
                // backdrop is clear where nothing dims it).
                let all = [((0.0, 0.0, 1.0e5, 1.0e5), 0.0)];
                lite_ui::glass::set_region(cx, id, if lite_ui::glass::blurs(self.layer) { &all } else { &[] });
                id
            }
        };
        self.id = Some(id);
        if !self.shown {
            let qh = cx.qh.clone();
            let mgr = cx.alpha_manager().cloned();
            if let Some(w) = cx.win(id) {
                self.alpha = w.ui.enable_opacity(mgr.as_ref(), &qh);
                let _ = w.ui.set_opacity(0.0);
            }
            self.anim.set(0.0);
        }
        self.shown = true;
        self.closing = false;
        self.cache = None;
        self.anim.to(1.0, anim::NORMAL, Ease::OutCubic);
        cx.mark(id);
        bus::panel_opened(self.name);
    }

    /// The panel stands in the tone of the window in use, from right after it opened. The
    /// answers come through [`Overlay::message`]. `app`: that window's, when who asked for
    /// the panel said it; else sway is asked, which takes the netbook 9 ms.
    pub fn take_tone<A: App>(&mut self, cx: &mut Cx<A>, app: Option<&str>) {
        if app.is_some() || lite_ui::tint::grey() {
            return self.stand_over(cx, app);
        }
        self.stand_over(cx, sway::in_use_now().as_deref());
    }

    /// The panel stands in the tone of `app`'s window, or in none.
    pub fn stand_over<A: App>(&mut self, cx: &mut Cx<A>, app: Option<&str>) {
        let tint = self.tone.over(app, self.name);
        self.wear(cx, tint);
    }

    /// Reads a message: whether it was the tone of the window.
    pub fn message<A: App>(&mut self, cx: &mut Cx<A>, msg: &str) -> bool {
        let Some(tint) = self.tone.message(msg) else { return msg.starts_with("tone is ") };
        self.wear(cx, tint);
        true
    }

    fn wear<A: App>(&mut self, cx: &mut Cx<A>, tint: Option<Tint>) {
        if let Some(id) = self.id.filter(|&id| cx.exists(id) && cx.tint(id) != tint) {
            cx.set_tint(id, tint);
            // The picture that fades is in the old one.
            self.cache = None;
        }
    }

    /// Starts closing: the panel fades out, then hides (see [`Overlay::tick`]).
    pub fn close<A: App>(&mut self, cx: &mut Cx<A>) {
        if !self.is_open() {
            return;
        }
        self.closing = true;
        self.cache = None;
        self.anim.to(0.0, anim::FAST, Ease::InCubic);
        if !self.alpha {
            if let Some(id) = self.id {
                cx.mark(id);
            }
        }
        bus::panel_closed(self.name);
    }

    pub fn toggle<A: App>(&mut self, cx: &mut Cx<A>) {
        if self.is_open() {
            self.close(cx);
        } else {
            self.open(cx);
        }
    }

    /// Fading by being redrawn (no compositor alpha).
    pub fn cpu_fade(&self) -> bool {
        !self.alpha && (self.anim.running() || self.closing)
    }

    /// Whether the panel surface needs the next display frame for its fade.
    pub fn animating(&self) -> bool {
        self.shown && (self.cpu_fade() || (self.alpha && self.anim.running()))
    }

    /// Advances the fade; hides the surface once a closing fade ends.
    pub fn tick<A: App>(&mut self, cx: &mut Cx<A>) {
        self.tone.again(self.name);
        let Some(id) = self.id.filter(|_| self.shown) else { return };
        if !cx.exists(id) {
            // Its output went away with the panel on it: closed, ready to open again.
            (self.id, self.shown, self.closing, self.cache) = (None, false, false, None);
            return bus::panel_closed(self.name);
        }
        if self.anim.running() && self.alpha {
            // The compositor fades the picture already drawn. A frame that also
            // repaints carries the new opacity; otherwise commit just the opacity.
            let (t, qh) = (self.anim.value(), cx.qh.clone());
            if let Some(w) = cx.win(id).filter(|w| w.configured && w.ui.shown() && !w.ui.frame_pending()) {
                if w.ui.set_opacity(t) && !w.ui.dirty() {
                    w.ui.commit_frame(&qh);
                }
            }
        } else if self.anim.running() {
            cx.mark(id);
        } else if self.closing {
            self.hide(cx);
        } else if self.cache.take().is_some() {
            cx.mark(id); // first still frame: drawn directly
        } else if self.alpha {
            // The fade ended between two frames: land exactly on full opacity.
            if let Some(w) = cx.win(id).filter(|w| w.configured && w.ui.shown() && !w.ui.frame_pending()) {
                if w.ui.set_opacity(1.0) {
                    w.ui.wl.commit();
                }
            }
        }
    }

    /// Takes the panel off screen; the surface is kept for the next opening.
    fn hide<A: App>(&mut self, cx: &mut Cx<A>) {
        if let Some(w) = self.id.and_then(|id| cx.win(id)) {
            w.ui.unmap();
            w.configured = false;
        }
        self.shown = false;
        self.closing = false;
        self.cache = None;
    }

    /// Paints the backdrop and the panel drawn by `view`. While the panel fades on
    /// the CPU, `view` runs once into a cached layer that is then only blended.
    pub fn paint(&mut self, cv: &mut Canvas, view: impl FnOnce(&mut Canvas)) {
        // Glass cards and popups copy the wallpaper under them: the surface
        // starts below the bar.
        lite_ui::glass::set_origin(Some((0.0, BAR_H as f32)));
        self.paint_inner(cv, view);
        lite_ui::glass::set_origin(None);
    }

    fn paint_inner(&mut self, cv: &mut Canvas, view: impl FnOnce(&mut Canvas)) {
        let (w, h) = (cv.width(), cv.height());
        let backdrop = crate::theme::c(self.backdrop);
        if !self.cpu_fade() {
            fill_rect(cv, 0.0, 0.0, w as f32, h as f32, backdrop);
            return view(cv);
        }
        let t = self.anim.value();
        fill_rect(cv, 0.0, 0.0, w as f32, h as f32, lite_ui::color::fade(backdrop, t));
        if self.cache.is_none() {
            if let Some(mut layer) = Pixmap::new(w, h) {
                view(&mut Canvas::new(layer.as_mut(), 0, 0, w, h));
                let area = opaque_area(&layer);
                self.cache = Some((layer, area));
            }
        }
        if let Some((layer, area)) = &self.cache {
            let dy = ((1.0 - t) * 14.0).round();
            let pat = Pattern::new(layer.as_ref(), SpreadMode::Pad, FilterQuality::Nearest, t, Transform::from_translate(0.0, dy));
            let mut p = solid(Color::BLACK);
            p.shader = pat;
            p.anti_alias = false;
            if let Some(r) = Rect::from_xywh(area.0, area.1 + dy, area.2, area.3) {
                cv.fill_rect(r, &p, Transform::identity(), None);
            }
        }
    }
}
