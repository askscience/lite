//! The panel beside the picture: the media, the selected clip, the transcript
//! and the assistant. Every control is an operation on the project, or a
//! question for the assistant.

use lite_capture_core::editor::project::{Caption, Clip, Overlay, KEY_PROPS, TRANSITIONS};
use lite_capture_core::editor::speech::{self, Service};
use lite_ui::button::{Button, ButtonKind};
use lite_ui::clipboard::Clipboard;
use lite_ui::color::rgba;
use lite_ui::column::{Column, Ink, FIELD_H, PAD};
use lite_ui::media::{self as cards, Shape};
use lite_ui::textarea::{TaStyle, TextArea};
use lite_ui::timeline::{self, timecode};
use lite_ui::{i18n, swatches, Canvas, Text, R};
use serde_json::json;

use super::load::{Made, Want, STRIP};
use super::{t, visual, Ed, Editor};
use crate::icons;

/// The tabs of the panel.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Side {
    Media,
    Clip,
    Text,
    Ai,
}

/// The groups of the clip panel.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sec {
    Clip,
    Motion,
    Color,
    Effects,
    Audio,
    Trans,
}

/// The numbers of the clip panel.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum N {
    FadeIn,
    FadeOut,
    X,
    Y,
    Scale,
    Rotate,
    Opacity,
    Radius,
    CropL,
    CropR,
    CropT,
    CropB,
    Brightness,
    Contrast,
    Saturation,
    Gamma,
    Temperature,
    Blur,
    Sharpen,
    Vignette,
    Similarity,
    Softness,
    Volume,
    Gain,
    Denoise,
    /// The length of the transition of this number.
    Trans(u8),
}

/// How a number is written.
#[derive(Clone, Copy)]
enum Unit {
    Percent,
    Seconds(usize),
    Degrees,
    Plain(usize),
    Kelvin,
    Decibel,
}

impl Unit {
    fn write(self, v: f64) -> String {
        match self {
            Unit::Percent => format!("{}%", (v * 100.0).round()),
            Unit::Seconds(n) => format!("{v:.n$} s"),
            Unit::Degrees => format!("{}\u{b0}", v.round()),
            Unit::Plain(n) => format!("{v:.n$}"),
            Unit::Kelvin => format!("{} K", v.round()),
            Unit::Decibel => format!("{}{v:.1} dB", if v > 0.0 { "+" } else { "" }),
        }
    }
}

/// A number's name, its ends, its step, and how it is written.
type Spec = (&'static str, f64, f64, f64, Unit);

impl N {
    /// Its name, `v` as it is written, and 0 to 1 of its way.
    pub fn shown(self, v: f64) -> (&'static str, String, f32) {
        let (label, lo, hi, _, unit) = self.spec();
        (t(label), unit.write(v), ((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32)
    }

    fn spec(self) -> Spec {
        use Unit::*;
        match self {
            N::FadeIn => ("plugin.capture.editor.fadeIn", 0.0, 5.0, 0.1, Seconds(1)),
            N::FadeOut => ("plugin.capture.editor.fadeOut", 0.0, 5.0, 0.1, Seconds(1)),
            N::X => ("plugin.capture.insp.x", -1.0, 1.0, 0.005, Percent),
            N::Y => ("plugin.capture.insp.y", -1.0, 1.0, 0.005, Percent),
            N::Scale => ("plugin.capture.insp.scale", 0.1, 4.0, 0.01, Percent),
            N::Rotate => ("plugin.capture.insp.rotate", -180.0, 180.0, 1.0, Degrees),
            N::Opacity => ("plugin.capture.editor.opacity", 0.0, 1.0, 0.01, Percent),
            N::Radius => ("plugin.capture.editor.radius", 0.0, 1.0, 0.01, Percent),
            N::CropL => ("plugin.capture.insp.cropL", 0.0, 0.45, 0.005, Percent),
            N::CropR => ("plugin.capture.insp.cropR", 0.0, 0.45, 0.005, Percent),
            N::CropT => ("plugin.capture.insp.cropT", 0.0, 0.45, 0.005, Percent),
            N::CropB => ("plugin.capture.insp.cropB", 0.0, 0.45, 0.005, Percent),
            N::Brightness => ("plugin.capture.insp.brightness", -1.0, 1.0, 0.01, Plain(2)),
            N::Contrast => ("plugin.capture.insp.contrast", 0.0, 3.0, 0.01, Percent),
            N::Saturation => ("plugin.capture.insp.saturation", 0.0, 3.0, 0.01, Percent),
            N::Gamma => ("plugin.capture.insp.gamma", 0.1, 4.0, 0.01, Plain(2)),
            N::Temperature => ("plugin.capture.insp.temperature", 2000.0, 12000.0, 50.0, Kelvin),
            N::Blur => ("plugin.capture.insp.blur", 0.0, 10.0, 0.1, Plain(1)),
            N::Sharpen => ("plugin.capture.insp.sharpen", 0.0, 3.0, 0.05, Plain(2)),
            N::Vignette => ("plugin.capture.insp.vignette", 0.0, 1.0, 0.01, Percent),
            N::Similarity => ("plugin.capture.insp.similarity", 0.01, 1.0, 0.01, Percent),
            N::Softness => ("plugin.capture.insp.softness", 0.0, 1.0, 0.01, Percent),
            N::Volume => ("plugin.capture.editor.volume", 0.0, 2.0, 0.01, Percent),
            N::Gain => ("plugin.capture.insp.gain", -30.0, 30.0, 0.5, Decibel),
            N::Denoise => ("plugin.capture.insp.denoise", 0.0, 1.0, 0.1, Percent),
            N::Trans(_) => ("plugin.capture.insp.duration", 0.1, 4.0, 0.05, Seconds(2)),
        }
    }

    /// The property its keys animate.
    pub(super) fn prop(self) -> Option<&'static str> {
        let i = match self {
            N::X => 0,
            N::Y => 1,
            N::Scale => 2,
            N::Rotate => 3,
            N::Opacity => 4,
            N::Volume => 5,
            _ => return None,
        };
        Some(KEY_PROPS[i])
    }

    /// Its value without keys.
    pub(super) fn base(self, c: &Clip) -> f64 {
        let f = &c.fx;
        match self {
            N::FadeIn => c.fade_in,
            N::FadeOut => c.fade_out,
            N::X => c.rect.x,
            N::Y => c.rect.y,
            N::Scale => 1.0,
            N::Rotate => f.rotate,
            N::Opacity => c.opacity,
            N::Radius => c.radius,
            N::CropL => f.crop_l,
            N::CropR => f.crop_r,
            N::CropT => f.crop_t,
            N::CropB => f.crop_b,
            N::Brightness => f.brightness,
            N::Contrast => f.contrast,
            N::Saturation => f.saturation,
            N::Gamma => f.gamma,
            N::Temperature => f.temperature,
            N::Blur => f.blur,
            N::Sharpen => f.sharpen,
            N::Vignette => f.vignette,
            N::Similarity => f.chroma_similarity,
            N::Softness => f.chroma_blend,
            N::Volume => c.volume,
            N::Gain => f.gain_db,
            N::Denoise => f.denoise,
            N::Trans(_) => 0.0,
        }
    }

    /// The effect it sets, for `set_fx`.
    fn fx(self) -> Option<&'static str> {
        Some(match self {
            N::Rotate => "rotate",
            N::CropL => "crop_l",
            N::CropR => "crop_r",
            N::CropT => "crop_t",
            N::CropB => "crop_b",
            N::Brightness => "brightness",
            N::Contrast => "contrast",
            N::Saturation => "saturation",
            N::Gamma => "gamma",
            N::Temperature => "temperature",
            N::Blur => "blur",
            N::Sharpen => "sharpen",
            N::Vignette => "vignette",
            N::Similarity => "chroma_similarity",
            N::Softness => "chroma_blend",
            N::Gain => "gain_db",
            N::Denoise => "denoise",
            _ => return None,
        })
    }

    /// The value a slider at `at` (0 to 1) stands for.
    pub(super) fn at(self, at: f32) -> f64 {
        let (_, lo, hi, step, _) = self.spec();
        let v = ((lo + at as f64 * (hi - lo)) / step).round() * step;
        // No tails of binary fractions in the file.
        ((v * 1e4).round() / 1e4).clamp(lo, hi)
    }
}

pub const SPEEDS: [f64; 7] = [0.25, 0.5, 1.0, 1.5, 2.0, 4.0, 8.0];
/// Colours a green screen has; any other goes in the field.
pub const KEY_COLORS: [&str; 5] = ["#00ff00", "#00b140", "#0000ff", "#0047bb", "#ff00ff"];
pub const GOALS: [&str; 4] = ["tutorial", "vlog", "short", "clean"];

/// The placements of the clip panel: x, y, width, height.
pub fn places(ratio: f64) -> [(f64, f64, f64, f64); 4] {
    [(0.0, 0.0, 1.0, 1.0), (0.74, 0.66, 0.22, 0.22 * ratio), (0.04, 0.66, 0.22, 0.22 * ratio), (0.0, 0.0, 0.5, 1.0)]
}

// ---------- the texts ----------

/// The text fields of the panel.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Fld {
    Name,
    Html,
    AskGraphic,
    Caption,
    /// The green screen's colour.
    Hex,
    /// A change to this proposal.
    Refine(u8),
    Ask,
    Guide,
    /// The user's own style.
    Style,
}

impl Fld {
    pub fn single(self) -> bool {
        matches!(self, Fld::Name | Fld::AskGraphic | Fld::Hex | Fld::Refine(_))
    }
}

struct Field {
    f: Fld,
    area: TextArea,
    /// What the project had when the text was put in: its id and its text.
    from: (String, String),
}

/// The text fields, made when the panel first shows them.
#[derive(Default)]
pub struct Fields {
    list: Vec<Field>,
    pub focus: Option<Fld>,
    pub clip: Option<Clipboard>,
    pub pasting: bool,
}

impl Fields {
    pub fn scrolling(&self) -> bool {
        self.list.iter().any(|x| x.area.scrolling())
    }

    pub fn area(&mut self, f: Fld) -> &mut TextArea {
        let i = match self.list.iter().position(|x| x.f == f) {
            Some(i) => i,
            None => {
                let mut style = TaStyle::field(if f == Fld::Html { 12.0 } else { 13.5 });
                if f.single() {
                    (style.single_line, style.line_h) = (true, FIELD_H - 16.0);
                }
                let mut area = TextArea::new(style);
                area.max_len = if f == Fld::Html { 200_000 } else { 4000 };
                self.list.push(Field { f, area, from: Default::default() });
                self.list.len() - 1
            }
        };
        &mut self.list[i].area
    }

    pub fn get(&self, f: Fld) -> Option<&TextArea> {
        self.list.iter().find(|x| x.f == f).map(|x| &x.area)
    }

    pub fn focused(&self) -> Option<&TextArea> {
        self.get(self.focus?)
    }

    /// Takes the text out of `f`.
    pub fn empty(&mut self, f: Fld) {
        self.list.retain(|x| x.f != f);
        if self.focus == Some(f) {
            self.focus = None;
        }
    }

    pub fn text(&self, f: Fld) -> String {
        self.get(f).map(TextArea::text).unwrap_or_default()
    }

    /// Shows what the project has for `f`, unless the user is changing it.
    fn follow(&mut self, f: Fld, id: &str, value: &str, m: &Text) {
        let writing = self.focus == Some(f);
        self.area(f);
        let Some(x) = self.list.iter_mut().find(|x| x.f == f) else { return };
        if x.from.0 != id || (x.from.1 != value && !writing) {
            x.area.set_text(value, m);
            x.from = (id.to_string(), value.to_string());
        }
    }

    /// The text of `f` when it is not what the project has any more, with the
    /// id it is for.
    pub fn changed(&mut self, f: Fld) -> Option<(String, String)> {
        let x = self.list.iter_mut().find(|x| x.f == f)?;
        let now = x.area.text();
        (now != x.from.1).then(|| {
            x.from.1 = now.clone();
            (x.from.0.clone(), now)
        })
    }

    pub fn clipboard(&mut self) -> Option<&mut Clipboard> {
        if self.clip.is_none() {
            self.clip = Clipboard::connect();
        }
        self.clip.as_mut()
    }
}

/// Lays a text field out in the column, `rows` tall.
fn write(c: &mut Column<Ed>, f: &mut Fields, m: &Text, k: Fld, rows: u32) {
    let h = if k.single() { FIELD_H } else { rows as f32 * f.area(k).style.row_h() + 18.0 };
    let r = c.field(h, 0.0, Ed::Write(k));
    f.area(k).set_rect(r, m);
}

/// The name of a chosen service, or that there is none.
pub fn service_name(s: &Service) -> String {
    match s.id.as_str() {
        "" => t("lite.capture.service.none").into(),
        speech::LOCAL => t("lite.capture.service.local").into(),
        speech::CHAT => t("lite.capture.service.chat").into(),
        speech::SERVER | speech::WHISPER | speech::SUPERTONIC => s.url.clone(),
        id => lite_ai::Config::load().profiles.iter().find(|p| p.id == id).map_or_else(|| t("lite.capture.service.none").into(), |p| p.name.clone()),
    }
}

/// The services to choose from: ids and names.
pub fn services(listen: bool) -> Vec<(String, String)> {
    let mut v = vec![
        (String::new(), t("lite.capture.service.none").to_string()),
        (speech::LOCAL.into(), t("lite.capture.service.local").into()),
        (speech::CHAT.into(), t("lite.capture.service.chat").into()),
    ];
    v.extend(lite_ai::Config::load().profiles.into_iter().map(|p| (p.id, p.name)));
    v.push((speech::SERVER.into(), t("lite.capture.service.server").into()));
    let own = if listen { (speech::WHISPER, "lite.capture.service.whisper") } else { (speech::SUPERTONIC, "lite.capture.service.supertonic") };
    v.push((own.0.into(), t(own.1).into()));
    v
}

type Btn<'a> = (Button<'a>, Ed);

fn plain(label: &str, icon: lite_ui::icons::IconFn, k: Ed) -> Btn<'_> {
    (Button::new(label, ButtonKind::Secondary).icon(icon), k)
}

impl Editor {
    /// Lays the panel out again, where the pointer and the texts stay.
    pub fn lay_out_side(&mut self, text: &Text) {
        let r = self.lay.side;
        let mut c = std::mem::take(&mut self.col);
        c.begin(r);
        if r.3 > 0.0 {
            match self.side {
                Side::Media => self.lay_media(&mut c, text),
                Side::Clip => self.lay_item(&mut c, text),
                Side::Text => self.lay_text(&mut c, text),
                Side::Ai => self.lay_ai(&mut c, text),
            }
        }
        c.end();
        self.col = c;
    }

    pub(super) fn show_side(&mut self, s: Side) {
        if self.side != s {
            self.side = s;
            self.col.scroll.reset();
        }
        self.panel = true;
        self.out.push(super::Out::All);
    }

    fn lay_media(&self, c: &mut Column<Ed>, text: &Text) {
        let tr = i18n::t;
        let some = self.media_sel.is_some();
        c.buttons(text, &[plain(tr("plugin.capture.editor.import"), icons::plus, Ed::Import)], &[("ui/insert", some, Ed::Insert), ("ui/overwrite", some, Ed::Overwrite)]);
        if self.working > 0 {
            c.spinner();
        }
        if self.p.media.is_empty() {
            c.empty(text, icons::library, tr("plugin.capture.media.empty"), tr("plugin.capture.media.emptyHint"));
        }
        c.tiles(self.p.media.len().min(u16::MAX as usize), 112.0, 12.0, |w| cards::card_height_for(w, Shape::Wide), |i| Ed::Media(i as u16));
    }

    fn lay_item(&mut self, c: &mut Column<Ed>, text: &Text) {
        let Some(id) = self.sel.last().cloned() else {
            return c.empty(text, icons::properties, t("plugin.capture.editor.noSelection"), t("plugin.capture.editor.noSelectionHint"));
        };
        let p = self.p.clone();
        if let Some(x) = p.clips.iter().find(|x| x.id == id) {
            self.lay_clip(c, text, x);
        } else if let Some(o) = p.overlays.iter().find(|x| x.id == id) {
            self.lay_overlay(c, text, o);
        } else if let Some(x) = p.captions.iter().find(|x| x.id == id) {
            self.lay_caption(c, text, x);
        }
    }

    fn lay_overlay(&mut self, c: &mut Column<Ed>, text: &Text, o: &Overlay) {
        let f = &mut self.fields;
        if o.ghost {
            c.para(text, t("plugin.capture.editor.ghostHint"), Ink::Muted);
        }
        f.follow(Fld::Name, &o.id, &o.name, text);
        f.follow(Fld::Html, &o.id, &o.html, text);
        c.heading(t("plugin.capture.editor.name"));
        write(c, f, text, Fld::Name, 1);
        write(c, f, text, Fld::AskGraphic, 1);
        c.heading("HTML");
        write(c, f, text, Fld::Html, 9);
        c.buttons(text, &[plain(t("plugin.capture.editor.applyHtml"), lite_ui::icons::check, Ed::ApplyHtml)], &[("ui/trash", false, Ed::Delete)]);
    }

    fn lay_caption(&mut self, c: &mut Column<Ed>, text: &Text, x: &Caption) {
        self.fields.follow(Fld::Caption, &x.id, &x.text, text);
        c.heading(t("plugin.capture.editor.caption"));
        write(c, &mut self.fields, text, Fld::Caption, 3);
        c.buttons(text, &[], &[("ui/trash", false, Ed::Delete)]);
    }

    /// The playhead inside `c`, from its start.
    pub(super) fn inside(&self, c: &Clip) -> f64 {
        (self.player.time() - c.at).clamp(0.0, c.len())
    }

    /// The key of `prop` at the playhead.
    pub(super) fn key_here(&self, c: &Clip, prop: &str) -> Option<f64> {
        let u = self.inside(c);
        c.keys_of(prop).into_iter().map(|k| k.0).find(|k| (k - u).abs() < 0.5 / self.p.fps.max(1) as f64)
    }

    fn number(&self, c: &mut Column<Ed>, clip: &Clip, n: N) {
        let v = match (n, n.prop()) {
            (_, Some(prop)) => clip.value_at(prop, self.inside(clip), n.base(clip)),
            (N::Trans(i), _) => self.trans_of(clip).nth(i as usize).map_or(1.0, |x| x.dur),
            _ => n.base(clip),
        };
        self.slider(c, n, v, n.prop().map(|p| (clip.has_keys(p), self.key_here(clip, p).is_some())));
    }

    /// A slider, with a diamond when `keys` (has keys, has one here) says it
    /// can be animated.
    fn slider(&self, c: &mut Column<Ed>, n: N, v: f64, keys: Option<(bool, bool)>) {
        let (label, lo, hi, _, unit) = n.spec();
        let v = self.held.filter(|h| h.0 == n).map_or(v, |h| h.1);
        let at = ((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
        let (top, w) = (c.top(), c.width());
        if keys.is_some() {
            c.keep(34.0);
        }
        c.slider(t(label), &unit.write(v), at, Ed::Num(n));
        c.keep(0.0);
        if let Some((some, here)) = keys {
            let icon = if some && !here { "ui/key" } else { "ui/diamond" };
            c.tool_at(PAD + w - 13.0, top + 22.0, icon, here, Ed::Key(n));
        }
    }

    pub(super) fn trans_of<'a>(&'a self, c: &'a Clip) -> impl Iterator<Item = &'a lite_capture_core::editor::project::Transition> {
        self.p.transitions.iter().filter(|x| x.a == c.id || x.b == c.id)
    }

    fn section(&self, c: &mut Column<Ed>, s: Sec, name: &'static str) -> bool {
        if let Some(only) = self.only {
            // On a widget only its own groups, always open.
            if only.contains(&s) {
                c.heading(t(name));
            }
            return only.contains(&s);
        }
        let open = self.open.contains(&s);
        c.section(t(name), open, Ed::Section(s));
        open
    }

    fn lay_clip(&mut self, c: &mut Column<Ed>, text: &Text, x: &Clip) {
        let tr = i18n::t;
        let p = self.p.clone();
        let (Some(m), Some(track)) = (p.media(&x.media), p.track(&x.track)) else { return };
        let (video, audio) = (track.kind == "video", track.kind == "audio");
        c.para(text, &m.label, Ink::Text);
        if x.hold > 0.0 {
            c.para(text, tr("plugin.capture.insp.freeze"), Ink::Muted);
        }
        let split = super::linked(&p, x);

        if self.section(c, Sec::Clip, "plugin.capture.insp.clip") {
            if x.hold <= 0.0 && m.info.kind != "image" {
                c.para(text, &format!("{} \u{00d7}", tr("plugin.capture.editor.speed")), Ink::Muted);
                let names = SPEEDS.map(|v| if v == 0.25 { "\u{bc}".into() } else if v == 0.5 { "\u{bd}".into() } else { v.to_string() });
                let list: Vec<_> = names.iter().enumerate().map(|(i, n)| (n.as_str(), None, Ed::Speed(i as u8))).collect();
                // A speed of the assistant's may be none of them.
                c.segment(text, &list, SPEEDS.iter().position(|v| *v == x.speed).unwrap_or(usize::MAX));
                c.toggle(text, tr("plugin.capture.insp.reverse"), "", x.reverse, Ed::Reverse);
            }
            self.number(c, x, N::FadeIn);
            self.number(c, x, N::FadeOut);
        }
        if video {
            if self.section(c, Sec::Motion, "plugin.capture.insp.motion") {
                c.para(text, tr("plugin.capture.editor.place"), Ink::Muted);
                let names = ["plugin.capture.editor.full", "plugin.capture.editor.cornerR", "plugin.capture.editor.cornerL", "plugin.capture.editor.half"];
                let list: Vec<_> = names.iter().enumerate().map(|(i, n)| (tr(n), None, Ed::Place(i as u8))).collect();
                let at = places(p.width as f64 / p.height as f64).iter().position(|q| (q.0 - x.rect.x).abs() < 0.01 && (q.2 - x.rect.w).abs() < 0.01);
                c.segment(text, &list, at.unwrap_or(usize::MAX));
                for n in [N::X, N::Y, N::Scale, N::Rotate, N::Opacity, N::Radius, N::CropL, N::CropR, N::CropT, N::CropB] {
                    self.number(c, x, n);
                }
                c.buttons(text, &[], &[("ui/flip-h", x.fx.flip_h, Ed::FlipH), ("ui/flip-v", x.fx.flip_v, Ed::FlipV)]);
            }
            if self.section(c, Sec::Color, "plugin.capture.insp.color") {
                for n in [N::Brightness, N::Contrast, N::Saturation, N::Gamma, N::Temperature] {
                    self.number(c, x, n);
                }
                let lut = x.fx.lut.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(tr("plugin.capture.insp.noLut"));
                let name = format!("LUT: {lut}");
                let mut tools = vec![("ui/refresh", false, Ed::ResetColor)];
                if !x.fx.lut.is_empty() {
                    tools.insert(0, ("ui/close", false, Ed::LutOff));
                }
                c.buttons(text, &[plain(&name, lite_ui::icons::palette, Ed::Lut)], &tools);
            }
            if self.section(c, Sec::Effects, "plugin.capture.insp.effects") {
                for n in [N::Blur, N::Sharpen, N::Vignette] {
                    self.number(c, x, n);
                }
                let on = !x.fx.chroma.is_empty();
                c.toggle(text, tr("plugin.capture.insp.chroma"), "", on, Ed::Chroma);
                if on {
                    c.para(text, tr("plugin.capture.insp.keyColor"), Ink::Muted);
                    c.tiles(KEY_COLORS.len(), swatches::DOT, 8.0, |_| swatches::DOT, |i| Ed::KeyDot(i as u8));
                    self.fields.follow(Fld::Hex, &x.id, &x.fx.chroma, text);
                    write(c, &mut self.fields, text, Fld::Hex, 1);
                    self.number(c, x, N::Similarity);
                    self.number(c, x, N::Softness);
                }
                c.toggle(text, tr("plugin.capture.insp.stabilize"), tr("plugin.capture.insp.stabilizeHint"), x.fx.stabilize, Ed::Stabilize);
            }
        }
        if (audio || (video && m.info.audio_tracks > 0 && !split)) && self.section(c, Sec::Audio, "plugin.capture.insp.audio") {
            for n in [N::Volume, N::Gain, N::Denoise] {
                self.number(c, x, n);
            }
            if m.tracks.len() > 1 {
                c.para(text, tr("plugin.capture.editor.source"), Ink::Muted);
                let name = m.tracks.get(x.audio_track as usize).map_or("", |n| source_name(n));
                c.select(name, false, false, Ed::Source);
            }
            c.buttons(text, &[plain(tr("plugin.capture.insp.normalize"), icons::volume, Ed::Normalize)], &[]);
        }
        if self.section(c, Sec::Trans, "plugin.capture.insp.transitions") {
            let (mut start, mut end) = (false, false);
            for (i, tx) in self.trans_of(x).enumerate() {
                let i = i as u8;
                let out = tx.a == x.id;
                *(if out { &mut end } else { &mut start }) = true;
                c.para(text, tr(if out { "plugin.capture.insp.atEnd" } else { "plugin.capture.insp.atStart" }), Ink::Muted);
                let (top, w) = (c.top(), c.width());
                c.keep(40.0);
                c.select(trans_name(&tx.kind), false, tx.kind == "crossfade" || audio, Ed::Trans(i));
                c.keep(0.0);
                c.tool_at(PAD + w - 15.0, top + FIELD_H / 2.0, "ui/trash", false, Ed::TransDel(i));
                self.number(c, x, N::Trans(i));
            }
            let mut add = Vec::new();
            if !start {
                add.push(plain(tr("plugin.capture.insp.addStart"), icons::plus, Ed::TransStart));
            }
            if !end {
                add.push(plain(tr("plugin.capture.insp.addEnd"), icons::plus, Ed::TransEnd));
            }
            if !add.is_empty() {
                c.buttons(text, &add, &[]);
            }
        }
        c.gap(4.0);
        let mut tools = vec![("ui/scissors", false, Ed::Split)];
        if split {
            tools.push(("ui/unlink", false, Ed::Unlink));
        }
        if video && x.hold <= 0.0 {
            tools.push(("ui/snowflake", false, Ed::Freeze));
        }
        tools.extend([("ui/copy", false, Ed::Duplicate), ("ui/trash", false, Ed::Delete)]);
        c.buttons(text, &[], &tools);
    }

    fn lay_text(&self, c: &mut Column<Ed>, text: &Text) {
        let tr = i18n::t;
        c.para(text, tr("lite.capture.service.listen"), Ink::Muted);
        c.select(&service_name(&self.services.transcribe), false, false, Ed::Listener);
        let hearing = self.hearing();
        if self.said.is_empty() {
            let (title, body) = match &hearing {
                Some(Ok(_)) => (tr("plugin.capture.text.running"), tr("plugin.capture.text.hint").to_string()),
                Some(Err(e)) => (tr("plugin.capture.text.none"), e.clone()),
                None => (tr("plugin.capture.text.none"), tr("plugin.capture.text.hint").to_string()),
            };
            c.empty(text, icons::text, title, &body);
        }
        if let Some(Ok(f)) = hearing {
            return c.progress(f);
        }
        let waits = self.said.is_empty() || !lite_capture_core::editor::ops::unheard(&self.p).is_empty();
        if waits {
            c.wide_button(Button::new(tr("plugin.capture.text.transcribe"), ButtonKind::Primary).icon(icons::text), Ed::Transcribe);
        }
        if self.said.is_empty() {
            return;
        }
        c.para(text, tr("plugin.capture.text.how"), Ink::Muted);
        c.wide_button(Button::new(tr("plugin.capture.text.cut"), ButtonKind::Secondary).icon(icons::scissors).disabled(self.chosen.is_empty()), Ed::CutLines);
        for (i, s) in self.said.iter().enumerate().take(u16::MAX as usize) {
            c.passage(text, &timecode(s.from, 0), &s.text, self.chosen.contains(&s.id), Ed::LineTime(i as u16), Ed::Line(i as u16));
        }
    }

    fn lay_ai(&mut self, c: &mut Column<Ed>, text: &Text) {
        let tr = i18n::t;
        let p = self.p.clone();
        let f = &mut self.fields;
        if !p.proposals.is_empty() {
            c.heading(tr("plugin.capture.ai.proposals"));
        }
        for (i, x) in p.proposals.iter().enumerate().take(u8::MAX as usize) {
            let i = i as u8;
            c.para(text, if x.summary.is_empty() { tr("plugin.capture.ai.untitled") } else { &x.summary }, Ink::Text);
            c.para(text, &i18n::tf("plugin.capture.ai.ops", &[("n", &x.ops.len().to_string())]), Ink::Muted);
            c.buttons(text, &[(Button::new(tr("plugin.capture.ai.accept"), ButtonKind::Primary).icon(lite_ui::icons::check), Ed::Accept(i)), plain(tr("plugin.capture.ai.reject"), icons::close, Ed::Reject(i))], &[]);
            // The text belongs to its proposal, not to its place in the list.
            f.follow(Fld::Refine(i), &x.id, "", text);
            write(c, f, text, Fld::Refine(i), 1);
        }
        c.heading(tr("plugin.capture.ai.ask"));
        write(c, f, text, Fld::Ask, 4);
        c.buttons(text, &[(Button::new(tr("plugin.capture.ai.send"), ButtonKind::Primary).icon(lite_ui::icons::send), Ed::Ask)], &[]);
        c.heading(tr("plugin.capture.ai.editAllTitle"));
        let goals: Vec<_> = GOALS.iter().enumerate().map(|(i, g)| (i18n::tn("plugin.capture.ai.goal", g), None, Ed::Goal(i as u8))).collect();
        for (n, pair) in goals.chunks(2).enumerate() {
            c.segment(text, pair, (self.goal as usize).wrapping_sub(n * 2));
        }
        write(c, f, text, Fld::Guide, 3);
        c.buttons(text, &[plain(tr("plugin.capture.ai.editAll"), icons::wand, Ed::EditAll)], &[]);
        c.heading(tr("plugin.capture.ai.style"));
        c.para(text, if p.style.guide.is_empty() { tr("plugin.capture.ai.styleEmpty") } else { &p.style.guide }, Ink::Muted);
        f.follow(Fld::Style, &p.id, &p.style.user, text);
        write(c, f, text, Fld::Style, 3);
        c.toggle(text, tr("plugin.capture.ai.lock"), "", p.style.locked, Ed::KeepStyle);
        c.buttons(text, &[plain(tr("plugin.capture.ai.newStyle"), lite_ui::icons::refresh, Ed::NewStyle)], &[]);
        c.para(text, tr("lite.capture.service.speak"), Ink::Muted);
        c.select(&service_name(&self.services.speak), false, false, Ed::Speaker);
    }

    // ---------- changes ----------

    /// A slider let go at `v`: what it means for the project.
    pub(super) fn set_num(&mut self, n: N, v: f64) {
        let Some(c) = self.sel.last().and_then(|s| self.clip(s)).cloned() else { return };
        let (id, u) = (c.id.clone(), self.inside(&c));
        let op = match (n, n.prop()) {
            (N::Trans(i), _) => {
                let Some(x) = self.trans_of(&c).nth(i as usize).map(|x| x.id.clone()) else { return };
                json!({"op": "set_transition", "id": x, "dur": v})
            }
            // An animated value changes at the playhead; a scale is always one.
            (_, Some(prop)) if c.has_keys(prop) || (n == N::Scale && (v - 1.0).abs() > 1e-6) => json!({"op": "add_key", "clip": id, "prop": prop, "t": u, "v": v}),
            (N::Scale, _) => {
                self.out.push(super::Out::Panel);
                return;
            }
            (N::X | N::Y, _) => {
                let r = c.rect;
                let (x, y) = if n == N::X { (v, r.y) } else { (r.x, v) };
                json!({"op": "set_clip", "clip": id, "rect": {"x": x, "y": y, "w": r.w, "h": r.h}})
            }
            _ => match n.fx() {
                Some(k) => json!({"op": "set_fx", "clip": id, k: v}),
                None => {
                    let k = match n {
                        N::FadeIn => "fade_in",
                        N::FadeOut => "fade_out",
                        N::Opacity => "opacity",
                        N::Radius => "radius",
                        _ => "volume",
                    };
                    json!({"op": "set_clip", "clip": id, k: v})
                }
            },
        };
        self.op(op);
    }

    pub(super) fn slide_to(&mut self, n: N, x: f32) {
        if let Some(at) = self.col.slider_at(Ed::Num(n), x) {
            self.held = Some((n, n.at(at)));
            self.out.push(super::Out::Panel);
        }
    }

    // ---------- painting ----------

    /// A rectangle of the panel's content, in the window.
    pub(super) fn on_screen(&self, r: R) -> R {
        let v = self.col.view();
        (v.0 + r.0, v.1 + r.1 - self.col.scroll.offset(), r.2, r.3)
    }

    pub(crate) fn paint_side(&self, cv: &mut Canvas, text: &mut Text, fx: &impl Fn(Ed) -> f32) {
        self.col.paint(cv, text, fx, |cv, text, k, r| match k {
            Ed::Write(f) => {
                if let Some(a) = self.fields.get(f) {
                    let own = a.rect();
                    cv.shifted(r.0 - own.0, r.1 - own.1, |cv| a.paint(cv, text, hint(f)));
                }
            }
            Ed::KeyDot(i) => {
                let c = KEY_COLORS[i as usize % KEY_COLORS.len()];
                let on = self.sel.last().and_then(|s| self.clip(s)).is_some_and(|x| x.fx.chroma.eq_ignore_ascii_case(c));
                let d = swatches::DOT.min(r.2);
                swatches::dot(cv, (r.0 + (r.2 - d) / 2.0, r.1, d, d), hex(c), on, fx(k));
            }
            Ed::Media(i) => self.paint_card(cv, text, r, i as usize, fx(k)),
            _ => {}
        });
    }

    fn paint_card(&self, cv: &mut Canvas, text: &mut Text, r: R, i: usize, hover: f32) {
        let Some(m) = self.p.media.get(i) else { return };
        let on = self.media_sel.as_deref() == Some(&m.id);
        if on {
            lite_ui::canvas::fill_rrect(cv, r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 2.0, 10.0, lite_ui::data::selected_fill());
        }
        let uses = self.p.clips.iter().filter(|c| c.media == m.id).count();
        let sub = if uses > 0 { i18n::tf("plugin.capture.media.uses", &[("n", &uses.to_string())]) } else { String::new() };
        let icon = if visual(m) { "ui/video" } else { "ui/volume" };
        cards::card(cv, text, r, None, icon, &m.label, &sub, Shape::Wide, false, hover);
        let a = cards::art_rect_for(r, Shape::Wide);
        if let Some(Made::Strip(s)) = self.loader.get(&Want::Strip(m.path.clone())) {
            // Its first picture.
            timeline::film(cv, a, s.as_ref(), STRIP, 0.0, 0.0);
        }
        if m.info.kind != "image" {
            cards::art_badge(cv, text, a, &timecode(m.info.duration, 0), None);
        }
    }
}

/// What an empty field says.
fn hint(f: Fld) -> &'static str {
    let tr = i18n::t;
    match f {
        Fld::AskGraphic => tr("plugin.capture.editor.askGraphic"),
        Fld::Refine(_) => tr("plugin.capture.ai.refinePh"),
        Fld::Ask => tr("plugin.capture.ai.askPh"),
        Fld::Guide => tr("plugin.capture.ai.guidePh"),
        Fld::Style => tr("plugin.capture.ai.stylePh"),
        _ => "",
    }
}

/// A colour written `#rrggbb`.
pub fn hex(s: &str) -> Option<lite_ui::tiny_skia::Color> {
    let h = s.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii())?;
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, 1.0))
}

/// The name of a sound stream of a recording (`mix`, `mic`, `desktop`), or the
/// one the file gives it.
pub fn source_name(n: &str) -> &str {
    match n {
        "mix" => t("plugin.capture.editor.track.mix"),
        "mic" => t("plugin.capture.editor.track.mic"),
        "desktop" => t("plugin.capture.editor.track.desktop"),
        n => n,
    }
}

pub fn trans_name(kind: &str) -> &'static str {
    // Only names the project's own list has reach the catalogue.
    let k = TRANSITIONS.iter().map(|(k, _)| *k).find(|k| *k == kind).unwrap_or("crossfade");
    i18n::tn("plugin.capture.trans", k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slider_gives_whole_steps_and_its_ends() {
        assert_eq!((N::X.at(0.0), N::X.at(1.0), N::X.at(0.5)), (-1.0, 1.0, 0.0));
        assert_eq!(N::Temperature.at(0.4503), 6500.0);
        assert_eq!(N::Volume.at(0.333), 0.67);
        assert_eq!(N::Gain.at(1.0), 30.0);
    }

    #[test]
    fn numbers_are_written_with_their_unit() {
        let w = |n: N, v| n.spec().4.write(v);
        assert_eq!([w(N::Gain, 3.0), w(N::Gain, -3.5), w(N::Opacity, 0.5), w(N::FadeIn, 1.0)], ["+3.0 dB", "-3.5 dB", "50%", "1.0 s"]);
        assert_eq!(w(N::Temperature, 6500.0), "6500 K");
    }

    #[test]
    fn a_text_being_written_is_not_replaced() {
        let (mut f, m) = (Fields::default(), Text::new());
        f.follow(Fld::Caption, "k1", "one", &m);
        assert_eq!(f.text(Fld::Caption), "one");
        f.focus = Some(Fld::Caption);
        f.area(Fld::Caption).insert("so ", &m);
        // The assistant changed something else meanwhile.
        f.follow(Fld::Caption, "k1", "one", &m);
        let (id, now) = f.changed(Fld::Caption).unwrap();
        assert_eq!((id.as_str(), now.len()), ("k1", 6));
        assert!(f.changed(Fld::Caption).is_none());
        // Another caption is another text.
        f.follow(Fld::Caption, "k2", "two", &m);
        assert_eq!(f.text(Fld::Caption), "two");
    }

    #[test]
    fn colours_are_read_or_refused() {
        assert!(KEY_COLORS.iter().all(|c| hex(c).is_some()));
        assert!(["", "#12", "00ff00", "#gg0000", "#\u{e8}\u{e8}\u{e8}"].iter().all(|c| hex(c).is_none()));
    }
}
