//! Buttons: a pill with a label and an optional leading icon in four looks
//! ([`Button`]) and a button that is only an icon ([`IconButton`]: bare, the key button
//! of a page, round and soft beside it, on a color or over a picture, at rest, on,
//! chosen or disabled).
//! LiteAura: `button.js` (`button`, `iconButton`, `toolButton`).
//!
//! [`crate::widgets`] re-exports [`button`], [`icon_button`], [`Button`] and
//! [`ButtonKind`], where they were first.

use resvg::tiny_skia::Color;

use crate::access::{self, Info};
use crate::canvas::{fill_circle, fill_rrect, Canvas};
use crate::color::{fade, mix, rgba};
use crate::geom::{inflate, R};
use crate::icon;
use crate::icons::IconFn;
use crate::text::{Metrics, Text, Weight};
use crate::theme;
use crate::widgets::highlight;

/// How a button looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonKind {
    /// The main action: the key color (`palette.key`).
    Primary,
    /// Any other action: a soft fill.
    Secondary,
    /// No background until hovered.
    Ghost,
    /// What deletes: the danger color, filled.
    Danger,
}

/// Height of a pill in a page or a dialog.
pub const PILL_H: f32 = 40.0;
/// Side of a page's key button, of the smaller one (a player, a toolbar) and of the
/// round buttons beside the first.
pub const KEY: f32 = 54.0;
pub const KEY_SMALL: f32 = 42.0;
pub const ROUND: f32 = 42.0;
/// Side of a bare icon button of a window's top bar, and its icon.
pub const ICON: f32 = 34.0;
pub const ICON_GLYPH: f32 = 20.0;
/// How far a key button reaches out of its rectangle: its shadow, and the little it
/// grows under the pointer. Repaint this much around it when its hover changes.
pub const KEY_REACH: f32 = 22.0;

/// Text size of a [`button`].
pub const BUTTON_TEXT: f32 = 14.0;
const BUTTON_ICON: f32 = 16.0;
/// Room around the label of a button sized by [`Button::width`].
const BUTTON_PAD: f32 = 18.0;

/// A button with a label, a leading icon or both. [`button`] is the plain text
/// one; build this for an icon or another text size:
///
/// ```ignore
/// Button::new("Stop", ButtonKind::Primary).icon(icons::stop).paint(cv, &mut text, r, hover);
/// let w = Button::new("Cancel", ButtonKind::Secondary).width(&text);
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Button<'a> {
    pub label: &'a str,
    pub icon: Option<IconFn>,
    /// The leading icon by catalog name instead (`ui/book`); empty: `icon`'s.
    pub glyph: &'a str,
    pub kind: ButtonKind,
    /// Text size; the icon is 16 px whatever it is.
    pub size: f32,
    /// Drawn faint, with no hover (an action not available now).
    pub disabled: bool,
}

impl<'a> Button<'a> {
    pub fn new(label: &'a str, kind: ButtonKind) -> Button<'a> {
        Button { label, icon: None, glyph: "", kind, size: BUTTON_TEXT, disabled: false }
    }

    /// With a leading icon.
    pub fn icon(self, icon: IconFn) -> Button<'a> {
        Button { icon: Some(icon), ..self }
    }

    /// With a leading catalog icon by name; none when `glyph` is empty.
    pub fn named(self, glyph: &'a str) -> Button<'a> {
        Button { glyph, ..self }
    }

    /// With text of `size` px.
    pub fn size(self, size: f32) -> Button<'a> {
        Button { size, ..self }
    }

    /// Drawn faint when `disabled`.
    pub fn disabled(self, disabled: bool) -> Button<'a> {
        Button { disabled, ..self }
    }

    fn label_w(&self, text: &impl Metrics) -> f32 {
        if self.label.is_empty() {
            0.0
        } else {
            text.width(self.label, self.size, Weight::Medium)
        }
    }

    fn icon_w(&self) -> f32 {
        if self.icon.is_none() && self.glyph.is_empty() {
            0.0
        } else if self.label.is_empty() {
            BUTTON_ICON
        } else {
            BUTTON_ICON + 8.0
        }
    }

    /// The width the button needs for its label and icon.
    pub fn width(&self, text: &impl Metrics) -> f32 {
        (self.label_w(text) + self.icon_w() + 2.0 * BUTTON_PAD).ceil()
    }

    /// Paints the button filling `r`, icon and label centered; a label too long is
    /// cut with an ellipsis. `hover` goes from 0 to 1.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, r: R, hover: f32) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        access::add(cv, r, || Info::button(self.label).disabled(self.disabled));
        let _parts = access::quiet(cv);
        let th = theme::current();
        let down = if self.disabled { 0.0 } else { crate::motion::pressed(cv, r, hover) };
        // A press takes the ground in by a pixel; the label stays where it is.
        let r = (r.0 + down, r.1 + down, r.2 - 2.0 * down, r.3 - 2.0 * down);
        let radius = th.pill(r.3);
        let fg = match self.kind {
            _ if self.disabled => {
                let bg = match self.kind {
                    ButtonKind::Primary => Some("control.button"),
                    ButtonKind::Secondary => Some("control.button_secondary"),
                    ButtonKind::Danger => Some("control.button_danger"),
                    ButtonKind::Ghost => None,
                };
                if let Some(bg) = bg {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, fade(th.color(bg), if self.kind == ButtonKind::Secondary { 0.5 } else { 0.35 }));
                }
                th.color("palette.faint")
            }
            ButtonKind::Primary => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, mix(th.color("control.button"), th.color("control.button_hover"), hover));
                th.color("control.button_text")
            }
            ButtonKind::Secondary => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, th.color("control.button_secondary"));
                highlight(cv, r, radius, 0.08, hover);
                th.color("palette.text")
            }
            ButtonKind::Ghost => {
                highlight(cv, r, radius, 0.10, hover);
                th.color("palette.text")
            }
            ButtonKind::Danger => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, mix(th.color("control.button_danger"), Color::WHITE, 0.08 * hover));
                th.color("control.button_danger_text")
            }
        };
        press_layer(cv, r, radius, down);
        let r = (r.0 - down, r.1 - down, r.2 + 2.0 * down, r.3 + 2.0 * down);
        let (lw, iw) = (self.label_w(text), self.icon_w());
        let max = (r.2 - 16.0 - iw).max(8.0);
        let mut x = (r.0 + (r.2 - (lw.min(max) + iw)) / 2.0).round();
        let cy = r.1 + r.3 / 2.0;
        if !self.glyph.is_empty() {
            icon::draw(cv, self.glyph, x + BUTTON_ICON / 2.0, cy, BUTTON_ICON, fg);
        } else if let Some(draw) = self.icon {
            draw(cv, x + BUTTON_ICON / 2.0, cy, BUTTON_ICON, fg);
        }
        x += iw;
        if !self.label.is_empty() {
            text.draw_fit(cv, self.label, x, (cy + self.size * 0.36).round(), self.size, Weight::Medium, fg, max);
        }
    }
}

/// What a press lays over a button's ground.
fn press_layer(cv: &mut Canvas, r: R, radius: f32, down: f32) {
    if down > 0.004 {
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, fade(theme::current().color("control.hover"), 0.10 * down));
    }
}

/// A button with a text label, centered in `r`. `hover` goes from 0 to 1.
pub fn button(cv: &mut Canvas, text: &mut Text, r: R, label: &str, kind: ButtonKind, hover: f32) {
    Button::new(label, kind).paint(cv, text, r, hover);
}

/// What an [`IconButton`] shows.
#[derive(Clone, Copy, Debug)]
enum Glyph<'a> {
    Name(&'a str),
    Draw(IconFn),
}

/// What an [`IconButton`] stands on.
#[derive(Clone, Copy, Debug)]
enum Face {
    /// Nothing until hovered.
    Bare,
    /// The key color on a soft shadow (a page's main action, play).
    Key,
    /// A soft disc (what stands beside the key button).
    Soft,
    /// A color of its own.
    Fill(Color),
    /// A dark see-through disc, for a button over a picture.
    Picture,
}

/// Size of the glyph of an [`IconButton`] on nothing and on a face, as a part
/// of the button.
const GLYPH: f32 = 0.6;
const FACE_GLYPH: f32 = 0.476;
/// Play and pause are drawn a little smaller, and so is any sign on the large key.
const PLAY_GLYPH: f32 = 0.375;

/// A button that is only an icon. Round, with nothing behind it until hovered,
/// unless told otherwise:
///
/// ```ignore
/// IconButton::new("ui/trash").color(muted).paint(cv, r, hover);
/// IconButton::new("ui/undo").disabled(!can_undo).paint(cv, r, hover);
/// IconButton::draw(icons::brush).corner(8.0).selected(on).paint(cv, r, hover);
/// IconButton::play(playing).paint(cv, r, hover);                 // the key button
/// IconButton::new("ui/heart").soft().paint(cv, r, hover);         // beside it
/// IconButton::new("ui/chevron-left").over_picture().paint(cv, r, hover);
/// ```
#[derive(Clone, Copy, Debug)]
pub struct IconButton<'a> {
    glyph: Glyph<'a>,
    px: Option<f32>,
    color: Option<Color>,
    corner: Option<f32>,
    strength: f32,
    face: Face,
    active: bool,
    wash: bool,
    disabled: bool,
}

impl<'a> IconButton<'a> {
    fn with(glyph: Glyph<'a>) -> IconButton<'a> {
        IconButton { glyph, px: None, color: None, corner: None, strength: 0.10, face: Face::Bare, active: false, wash: false, disabled: false }
    }

    /// With a catalog icon by name (`ui/trash`).
    pub fn new(name: &'a str) -> IconButton<'a> {
        IconButton::with(Glyph::Name(name))
    }

    /// With an icon drawn by `icon`.
    pub fn draw(icon: IconFn) -> IconButton<'a> {
        IconButton::with(Glyph::Draw(icon))
    }

    /// The play button of a page or a player: the key button ([`KEY`] or
    /// [`KEY_SMALL`]) with play, or pause while `playing`.
    pub fn play(playing: bool) -> IconButton<'a> {
        IconButton::new(if playing { "ui/pause" } else { "ui/play" }).key()
    }

    /// The icon's size in px (60% of the button, 42% on a face).
    pub fn size(self, px: f32) -> IconButton<'a> {
        IconButton { px: Some(px), ..self }
    }

    /// The icon's color at rest (the text color, or the face's own).
    pub fn color(self, color: Color) -> IconButton<'a> {
        IconButton { color: Some(color), ..self }
    }

    /// The whole rectangle with corners of `radius` instead of a disc.
    pub fn corner(self, radius: f32) -> IconButton<'a> {
        IconButton { corner: Some(radius), ..self }
    }

    /// How strong the hover is (0.10): more over a dark picture.
    pub fn strength(self, strength: f32) -> IconButton<'a> {
        IconButton { strength, ..self }
    }

    /// The key button: a page's main action, one on a page. It reaches [`KEY_REACH`]
    /// out of its rectangle.
    pub fn key(self) -> IconButton<'a> {
        IconButton { face: Face::Key, ..self }
    }

    /// [`IconButton::key`], under its first name.
    pub fn accent(self) -> IconButton<'a> {
        self.key()
    }

    /// On a soft disc: the other actions of a page, beside its key button.
    pub fn soft(self) -> IconButton<'a> {
        IconButton { face: Face::Soft, ..self }
    }

    /// On a color of its own.
    pub fn fill(self, color: Color) -> IconButton<'a> {
        IconButton { face: Face::Fill(color), ..self }
    }

    /// On a dark disc, the icon white: over a photo or a video.
    pub fn over_picture(self) -> IconButton<'a> {
        IconButton { face: Face::Picture, ..self }
    }

    /// The icon in the accent: what it turns on is on.
    pub fn active(self, on: bool) -> IconButton<'a> {
        IconButton { active: on, ..self }
    }

    /// The icon in the accent on a wash of it: the chosen tool of a row.
    pub fn selected(self, on: bool) -> IconButton<'a> {
        IconButton { active: on, wash: on, ..self }
    }

    /// Faint and with no hover: not available now.
    pub fn disabled(self, disabled: bool) -> IconButton<'a> {
        IconButton { disabled, ..self }
    }

    fn glyph_px(&self, r: R) -> f32 {
        let part = match (self.face, self.glyph) {
            (Face::Bare, _) => GLYPH,
            (Face::Key, Glyph::Name("ui/play" | "ui/pause")) => PLAY_GLYPH,
            (Face::Key, _) if r.2.min(r.3) >= 50.0 => PLAY_GLYPH,
            _ => FACE_GLYPH,
        };
        self.px.unwrap_or_else(|| (r.2.min(r.3) * part).round())
    }

    fn ink(&self, th: &theme::Theme) -> Color {
        if self.disabled {
            return if matches!(self.face, Face::Picture) { rgba(255, 255, 255, 0.3) } else { th.color("palette.faint") };
        }
        if self.active {
            return th.accent_ink();
        }
        self.color.unwrap_or_else(|| match self.face {
            Face::Bare | Face::Soft | Face::Fill(_) => th.color("palette.text"),
            Face::Key => th.color("control.button_text"),
            Face::Picture => rgba(255, 255, 255, 0.92),
        })
    }

    /// Paints it centered in `r`. `hover` goes from 0 to 1.
    pub fn paint(&self, cv: &mut Canvas, r: R, hover: f32) {
        // A key button's shadow reaches further than itself.
        let all = if matches!(self.face, Face::Key) { inflate(r, KEY_REACH) } else { r };
        if !cv.visible(all.0, all.1, all.2, all.3) {
            return;
        }
        access::add(cv, r, || Info::button("").icon(if let Glyph::Name(n) = self.glyph { n } else { "" }).on(self.active).disabled(self.disabled));
        let _parts = access::quiet(cv);
        let th = theme::current();
        let hover = if self.disabled { 0.0 } else { hover };
        let down = if self.disabled { 0.0 } else { crate::motion::pressed(cv, r, hover) };
        let px = self.glyph_px(r);
        let r = (r.0 + down, r.1 + down, r.2 - 2.0 * down, r.3 - 2.0 * down);
        let (cx, cy, d) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, r.2.min(r.3));
        let (area, radius) = match self.corner {
            Some(c) => (r, c.min(d / 2.0)),
            None => ((cx - d / 2.0, cy - d / 2.0, d, d), d / 2.0),
        };
        let plate = |cv: &mut Canvas, c: Color| match self.corner {
            Some(_) => fill_rrect(cv, r.0, r.1, r.2, r.3, radius, c),
            None => fill_circle(cv, cx, cy, d / 2.0, c),
        };
        match self.face {
            Face::Bare => {
                if self.wash {
                    let c = fade(th.color("palette.accent"), 0.2);
                    match self.corner {
                        Some(_) => plate(cv, c),
                        None => fill_circle(cv, cx, cy, d * 0.44, c),
                    }
                }
                highlight(cv, area, radius, self.strength, hover);
            }
            Face::Key if self.disabled => plate(cv, fade(th.color("control.button"), 0.35)),
            Face::Key => {
                // It grows a little under the pointer.
                let more = 0.025 * d * hover;
                let a = (area.0 - more, area.1 - more, area.2 + 2.0 * more, area.3 + 2.0 * more);
                key_shadow(cv, &th, a, radius + more);
                fill_rrect(cv, a.0, a.1, a.2, a.3, radius + more, th.color("control.button"));
            }
            Face::Soft => plate(cv, mix(th.color("control.button_secondary"), th.color("control.round_hover"), hover)),
            Face::Fill(c) => {
                plate(cv, if self.disabled { fade(c, 0.5) } else { c });
                highlight(cv, area, radius, self.strength, hover);
            }
            Face::Picture => plate(cv, rgba(0, 0, 0, 0.45 + 0.2 * hover)),
        }
        press_layer(cv, area, radius, down);
        let ink = self.ink(&th);
        match self.glyph {
            // On a key button play is solid.
            Glyph::Name("ui/play") if matches!(self.face, Face::Key) => play_solid(cv, cx, cy, px, ink),
            Glyph::Name(name) => {
                icon::draw(cv, name, cx, cy, px, ink);
            }
            Glyph::Draw(draw) => draw(cv, cx, cy, px, ink),
        }
    }
}

/// The play icon filled, as it is on a key button and on the picture cards.
pub fn play_solid(cv: &mut Canvas, cx: f32, cy: f32, px: f32, color: Color) {
    icon::draw(cv, "ui/play", cx, cy, px, color);
    let k = px / 24.0;
    let mut p = resvg::tiny_skia::PathBuilder::new();
    p.move_to(cx - 6.0 * k, cy - 8.0 * k);
    p.line_to(cx + 8.0 * k, cy);
    p.line_to(cx - 6.0 * k, cy + 8.0 * k);
    p.close();
    if let Some(p) = p.finish() {
        cv.fill_path(&p, &crate::canvas::paint(color), resvg::tiny_skia::FillRule::Winding, resvg::tiny_skia::Transform::identity(), None);
    }
}

/// How far the shadow of a key button reaches, grown under the pointer too.
const KEY_REACH: f32 = 24.0;

/// The soft shadow a key button stands on.
fn key_shadow(cv: &mut Canvas, th: &theme::Theme, r: R, radius: f32) {
    if th.flag("style.shadows") {
        let c = th.color("control.key_shadow");
        if th.content_color() <= 0.0 {
            return crate::canvas::soft_shadow(cv, (r.0, r.1, r.2, r.3, radius), 8.0, 2.0, fade(c, (0.4 * th.num("style.shadow_strength")).min(1.0)));
        }
        crate::canvas::soft_shadow(cv, (r.0, r.1, r.2, r.3, radius), 16.0, 5.0, fade(c, (0.56 * th.num("style.shadow_strength")).min(1.0)));
    }
}

/// The round hover background of an icon button centered at (cx, cy), for an
/// icon the app draws itself; any other is an [`IconButton`].
pub fn icon_button(cv: &mut Canvas, cx: f32, cy: f32, size: f32, hover: f32) {
    access::add(cv, square(cx, cy, size), || Info::button(""));
    highlight(cv, square(cx, cy, size), size / 2.0, 0.10, hover);
    let down = crate::motion::pressed(cv, square(cx, cy, size), hover);
    press_layer(cv, square(cx, cy, size), size / 2.0, down);
}

/// The square of side `size` centered at (cx, cy).
fn square(cx: f32, cy: f32, size: f32) -> R {
    (cx - size / 2.0, cy - size / 2.0, size, size)
}

/// A plain [`IconButton`] centered at (cx, cy): `icon` in `color`.
pub fn tool_button(cv: &mut Canvas, cx: f32, cy: f32, size: f32, icon: IconFn, color: Color, hover: f32) {
    IconButton::draw(icon).color(color).paint(cv, square(cx, cy, size), hover);
}

/// A round key button centered at (cx, cy) with `icon` (a window's main
/// action, "add").
pub fn round_button(cv: &mut Canvas, cx: f32, cy: f32, size: f32, icon: IconFn, hover: f32) {
    IconButton::draw(icon).key().paint(cv, square(cx, cy, size), hover);
}

#[cfg(test)]
mod tests {
    use super::*;
    use resvg::tiny_skia::Pixmap;

    const R40: R = (0.0, 0.0, 40.0, 40.0);

    fn shot(b: IconButton, hover: f32) -> Vec<u8> {
        let mut pm = Pixmap::new(40, 40).unwrap();
        b.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 40, 40), R40, hover);
        pm.take()
    }

    fn blank(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
        fill_circle(cv, cx, cy, s / 2.0, c);
    }

    #[test]
    fn glyph_sizes() {
        assert_eq!(IconButton::draw(blank).glyph_px(R40), 24.0);
        assert_eq!(IconButton::play(true).glyph_px((0.0, 0.0, KEY, KEY)), 20.0);
        assert_eq!(IconButton::play(true).glyph_px((0.0, 0.0, KEY_SMALL, KEY_SMALL)), 16.0);
        assert_eq!(IconButton::draw(blank).soft().glyph_px((0.0, 0.0, ROUND, ROUND)), 20.0);
        assert_eq!(IconButton::draw(blank).glyph_px((0.0, 0.0, ICON, ICON)), ICON_GLYPH);
        assert_eq!(IconButton::play(true).size(26.0).glyph_px(R40), 26.0);
        // The short side counts.
        assert_eq!(IconButton::draw(blank).glyph_px((0.0, 0.0, 40.0, 20.0)), 12.0);
    }

    #[test]
    fn a_disabled_button_shows_no_hover() {
        let b = IconButton::draw(blank).disabled(true);
        assert_eq!(shot(b, 0.0), shot(b, 1.0));
        for b in [IconButton::draw(blank), IconButton::draw(blank).soft(), IconButton::draw(blank).over_picture()] {
            assert_ne!(shot(b, 0.0), shot(b, 1.0));
        }
    }

    #[test]
    fn states_choose_the_ink() {
        let th = theme::current();
        let red = rgba(255, 0, 0, 1.0);
        let b = IconButton::draw(blank).color(red);
        assert_eq!(b.ink(&th), red);
        assert_eq!(b.active(true).ink(&th), th.accent_ink());
        assert_eq!(b.active(true).disabled(true).ink(&th), th.color("palette.faint"));
        assert_eq!(IconButton::play(false).ink(&th), th.color("control.button_text"));
    }

    #[test]
    fn a_wash_only_when_selected() {
        let corner = |v: &[u8]| v[(40 * 3 + 20) * 4 + 3];
        assert_eq!(corner(&shot(IconButton::draw(blank).active(true), 0.0)), 0);
        assert!(corner(&shot(IconButton::draw(blank).selected(true), 0.0)) > 0);
    }

    #[test]
    fn corners_fill_the_rectangle() {
        let near = |v: &[u8]| v[(40 * 2 + 6) * 4 + 3];
        let b = IconButton::draw(blank).fill(rgba(255, 255, 255, 1.0));
        assert_eq!(near(&shot(b, 0.0)), 0);
        assert!(near(&shot(b.corner(6.0), 0.0)) > 0);
    }
}
