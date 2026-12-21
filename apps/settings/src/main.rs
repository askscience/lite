//! lite-settings: the shell settings panel.
//!
//! Dock on or off, intellihide, icon size, background preset, the icon set and
//! its accent tint, the AI button's look (style, effect, what its dots react
//! to, roundness, with a live preview), and the apps pinned to the dock; a
//! button in the header opens
//! the theme editor (lite-theme). Every change is saved at once: the shell
//! settings to `~/.config/lite/settings.conf`, announced to the dock and the
//! background (`reload`); the icon keys (`icons.set`, `icons.tint`) and the AI
//! button's (`orb.*`) to the user's theme, which every running app follows.
//!
//! Settings › Tailscale ([`tailscale`]) is LiteAura's Tailscale setup
//! assistant: `lite-settings tailscale [PORT[:HTTPS_PORT][/PATH]]` opens it,
//! with the Funnel switch for an app's local port when one is given.
//! `lite-settings --tailscale-daemon` is the supervisor of the private
//! Tailscale (`lite_tailscale::daemon`), not a panel.
//!
//! Settings › Assistant ([`assistant`]) is LiteAura's Settings › Assistant
//! on `lite_ai`: the provider, the models, saved setups, thinking, and the
//! local model's card; `lite-settings assistant` opens it.
//! `lite-settings --ollama-daemon` is the supervisor of the Ollama Lite
//! downloaded (`lite_ai::ollama::daemon`), not a panel.
//!
//! Settings › Voice ([`voice`]) is LiteAura's Settings › Voice for Lite's
//! engines (`lite_voice`): the language, speech recognition and speech
//! output; `lite-settings voice` opens it.
//!
//! `lite-settings open|close|toggle` controls the running panel (or starts it open).

mod assistant;
mod tailscale;
mod voice;

use lite_core::apps::{self, App as DesktopApp};
use lite_core::overlay::Overlay;
use lite_core::theme::{accent, app_icon, c, card, dim, fg, n};
use lite_core::{bus, wallpaper, Settings};
use lite_ui::anim::{self, Anim, Ease, Fades};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{blend_pixmap_px, clipped, fill_circle, fill_rrect, paint as solid};
use lite_ui::scroll::Scroll;
use serde_json::Value;
use lite_ui::tiny_skia::{PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, Transform};
use lite_ui::dots::{now_ms, Effect, React};
use lite_ui::orb::{self, Orb};
use lite_ui::{i18n, icon, icons, inside, keys, theme, widgets, Canvas, Key, Text, Weight, R};
use std::time::{Duration, Instant};
use assistant::AiHit;
use tailscale::{Effect as TsEffect, TsHit};
use voice::VHit;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Switch {
    Dock,
    Intellihide,
    /// Accent-tinted icons (the theme key `icons.tint`).
    Tint,
}

const SWITCHES: [Switch; 3] = [Switch::Dock, Switch::Intellihide, Switch::Tint];

/// What a point of the panel does when clicked.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Close,
    /// Back from a page to the settings.
    Back,
    /// Opens the Tailscale page.
    Tailscale,
    Ts(TsHit),
    /// Opens the Assistant page.
    Assistant,
    Ai(AiHit),
    /// Opens the Voice page.
    Voice,
    Vc(VHit),
    /// A dialog's cancel and OK buttons.
    DialogCancel,
    DialogOk,
    /// Opens the theme editor.
    Theme,
    Toggle(Switch),
    Size(usize),
    Wallpaper(usize),
    /// An icon set (`icon::SETS`).
    IconSet(usize),
    Pin(usize),
    /// The AI button's plate (`orb::STYLES`), effect, what it reacts to, roundness.
    OrbStyle(usize),
    OrbEffect(usize),
    OrbReact(usize),
    OrbRadius,
}

/// Size of the AI button in the preview (the dock's medium icons).
const ORB_PREVIEW: f32 = 44.0;

/// The glyphs a set's preview shows: app identities, a folder, a line icon.
const PREVIEW: [&str; 4] = ["apps/notes", "ui/folder", "apps/calendar", "ui/settings"];
const PREVIEW_PX: u32 = 22;

/// What the panel shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Main,
    Tailscale,
    Assistant,
    Voice,
}

struct View {
    text: Text,
    page: Page,
    /// The Tailscale page (its worker starts the first time it shows).
    ts: tailscale::Page,
    /// The Assistant page (its worker starts the first time it shows).
    ai: assistant::Page,
    /// The line beside the Assistant row ("Off", or the setup in use).
    ai_summary: String,
    /// The Voice page (it asks the voice daemon when it shows).
    vc: voice::Page,
    /// The line beside the Voice row (the voice language).
    vc_summary: String,
    settings: Settings,
    apps: Vec<DesktopApp>,
    /// The fixed header's hits.
    hits: Vec<(R, Hit)>,
    /// The scrolled body's hits (kept when a repaint does not reach the body).
    body_hits: Vec<(R, Hit)>,
    panel: Option<R>,
    body: R,
    scroll: Scroll,
    fx: Fades<Hit>,
    /// Switch positions, sliding between off (0) and on (1).
    switches: [Anim; 3],
    /// Wallpaper thumbnails, painted once.
    thumbs: Vec<Pixmap>,
    /// Each icon set's preview glyphs, and the theme generation they were drawn for.
    previews: Vec<Vec<Option<Pixmap>>>,
    previews_gen: u64,
    /// The AI button's preview: LiteAura's demo exchange, looped while it shows.
    orb: Orb,
    /// Where the preview button is (screen), when painted.
    orb_at: Option<R>,
    /// The roundness slider's track, and the value while it is dragged.
    radius_track: (f32, f32),
    radius_drag: Option<f32>,
    /// The surface's size (dialogs center on it).
    win: (f32, f32),
}

/// The AI button's roundness on the slider (0..1 of `orb.radius` 0..50).
fn orb_radius() -> f32 {
    theme::current().num("orb.radius") / 50.0
}

/// A choice key's position in its list.
fn choice_index(key: &str, options: &[&str]) -> usize {
    let t = theme::current();
    options.iter().position(|o| *o == t.choice(key)).unwrap_or(0)
}

/// The icon set chosen in the theme, as a position in `icon::SETS`.
fn icon_set() -> usize {
    let t = theme::current();
    icon::SETS.iter().position(|s| *s == t.choice("icons.set")).unwrap_or(0)
}

/// Writes one icon key into the user's theme; every running app follows.
fn set_theme_key(key: &str, v: Value) {
    let t = theme::current();
    let mut values = t.user_values().clone();
    values.insert(key.to_string(), v);
    if let Err(e) = theme::write_user(&t.base, &values) {
        eprintln!("lite-settings: {}: {e}", theme::user_file().display());
    }
}

impl View {
    fn paint(&mut self, cv: &mut Canvas) {
        self.hits.clear();
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        self.win = (w, h);
        let pw = (w - 48.0).min(600.0);
        let ph = (h - 32.0).min(520.0);
        let r = (((w - pw) / 2.0).round(), 16.0, pw, ph);
        card(cv, r);
        self.panel = Some(r);
        let (x0, inner) = (r.0 + 24.0, pw - 48.0);
        let y = r.1 + 22.0;

        if self.page != Page::Main {
            let bb = (x0 - 8.0, r.1 + 14.0, 32.0, 32.0);
            widgets::highlight(cv, bb, 16.0, 0.10, self.fx.get(Hit::Back));
            icons::back(cv, bb.0 + 16.0, bb.1 + 16.0, 20.0, fg());
            self.hits.push((bb, Hit::Back));
            let title = match self.page {
                Page::Tailscale => i18n::t("settings.remote.ts.program"),
                Page::Voice => i18n::t("settings.section.voice"),
                _ => i18n::t("settings.section.assistant"),
            };
            self.text.draw_fit(cv, title, x0 + 32.0, y + 18.0, 18.0, Weight::Medium, c("panel.title"), inner - 112.0);
        } else {
            self.text.draw(cv, i18n::t("lite.settings.settings"), x0, y + 18.0, 18.0, Weight::Medium, c("panel.title"));
        }
        // Close button.
        let cb = (r.0 + pw - 48.0, r.1 + 14.0, 32.0, 32.0);
        widgets::highlight(cv, cb, 16.0, 0.10, self.fx.get(Hit::Close));
        icons::close(cv, cb.0 + 16.0, cb.1 + 16.0, 20.0, fg());
        self.hits.push((cb, Hit::Close));
        // Theme editor button, left of the close button.
        let tb = (cb.0 - 40.0, cb.1, 32.0, 32.0);
        widgets::highlight(cv, tb, 16.0, 0.10, self.fx.get(Hit::Theme));
        icons::palette(cv, tb.0 + 16.0, tb.1 + 16.0, 20.0, fg());
        self.hits.push((tb, Hit::Theme));

        // The rest scrolls under the header.
        let body = (r.0, y + 44.0, pw, r.1 + ph - 12.0 - (y + 44.0));
        self.body = body;
        let mut height = None;
        let top = body.1 - self.scroll.offset();
        clipped(cv, body, |cv| {
            self.body_hits.clear();
            let end = match self.page {
                Page::Main => self.paint_body(cv, x0, inner, top),
                Page::Tailscale => {
                    let fx = &self.fx;
                    let mut hits = Vec::new();
                    let end = self.ts.paint(cv, &mut self.text, x0 - 8.0, inner + 16.0, top, &|h| fx.get(Hit::Ts(h)), &mut hits);
                    self.body_hits.extend(hits.into_iter().map(|(r, h)| (r, Hit::Ts(h))));
                    end
                }
                Page::Assistant => {
                    let fx = &self.fx;
                    let mut hits = Vec::new();
                    let compact = lite_ui::compact::is_compact(w);
                    let end = self.ai.paint(cv, &mut self.text, x0, inner, top + 4.0, compact, &|h| fx.get(Hit::Ai(h)), &mut hits);
                    self.body_hits.extend(hits.into_iter().map(|(r, h)| (r, Hit::Ai(h))));
                    end
                }
                Page::Voice => {
                    let fx = &self.fx;
                    let mut hits = Vec::new();
                    let end = self.vc.paint(cv, &mut self.text, x0, inner, top + 4.0, &|h| fx.get(Hit::Vc(h)), &mut hits);
                    self.body_hits.extend(hits.into_iter().map(|(r, h)| (r, Hit::Vc(h))));
                    end
                }
            };
            height = Some(end - top);
        });
        if let Some(hgt) = height {
            self.scroll.layout(hgt + 8.0, body.3);
        }
        self.scroll.paint_bar(cv, (body.0, body.1, body.2 - 6.0, body.3));
        if self.page == Page::Tailscale {
            // Toasts at the bottom of the panel, a dialog over everything.
            if self.ts.toast.shown() {
                let t = self.ts.toast.place(&self.text, pw, ph);
                self.ts.toast.rect = Some((t.0 + r.0, t.1 + r.1, t.2, t.3));
                self.ts.toast.paint(cv, &mut self.text);
            }
            if let Some([cancel, ok]) = self.ts.dialog_buttons() {
                let hover = [self.fx.get(Hit::DialogCancel), self.fx.get(Hit::DialogOk)];
                self.ts.paint_dialog(cv, &mut self.text, w, h, hover);
                self.hits.push((cancel, Hit::DialogCancel));
                self.hits.push((ok, Hit::DialogOk));
            }
        }
        if self.page == Page::Assistant {
            if self.ai.toast.shown() {
                let t = self.ai.toast.place(&self.text, pw, ph);
                self.ai.toast.rect = Some((t.0 + r.0, t.1 + r.1, t.2, t.3));
                self.ai.toast.paint(cv, &mut self.text);
            }
            // An open select's menu over the panel; its rows take the pointer first.
            let fx = &self.fx;
            self.ai.paint_menu(cv, &mut self.text, &|h| fx.get(Hit::Ai(h)));
            if let Some(rows) = self.ai.menu_rows() {
                self.hits.splice(0..0, rows.into_iter().map(|(r, i)| (r, Hit::Ai(AiHit::Item(i)))));
            }
            if let Some([cancel, ok]) = self.ai.dialog_buttons() {
                let hover = [self.fx.get(Hit::DialogCancel), self.fx.get(Hit::DialogOk)];
                self.ai.paint_dialog(cv, &mut self.text, w, h, hover);
                self.hits.push((cancel, Hit::DialogCancel));
                self.hits.push((ok, Hit::DialogOk));
            }
        }
        if self.page == Page::Voice {
            if self.vc.toast.shown() {
                let t = self.vc.toast.place(&self.text, pw, ph);
                self.vc.toast.rect = Some((t.0 + r.0, t.1 + r.1, t.2, t.3));
                self.vc.toast.paint(cv, &mut self.text);
            }
            let fx = &self.fx;
            self.vc.paint_menu(cv, &mut self.text, &|h| fx.get(Hit::Vc(h)));
            if let Some(rows) = self.vc.menu_rows() {
                self.hits.splice(0..0, rows.into_iter().map(|(r, i)| (r, Hit::Vc(VHit::Item(i)))));
            }
            if let Some([cancel, ok]) = self.vc.dialog_buttons() {
                let hover = [self.fx.get(Hit::DialogCancel), self.fx.get(Hit::DialogOk)];
                self.vc.paint_dialog(cv, &mut self.text, w, h, hover);
                self.hits.push((cancel, Hit::DialogCancel));
                self.hits.push((ok, Hit::DialogOk));
            }
        }
    }

    /// The sections, from `y`; returns where they end.
    fn paint_body(&mut self, cv: &mut Canvas, x0: f32, inner: f32, mut y: f32) -> f32 {
        let section = |v: &mut View, cv: &mut Canvas, y: f32, key: &str| {
            v.text.draw(cv, i18n::tn("lite.settings", key), x0, y + 12.0, 12.0, Weight::Medium, c("panel.section"));
        };
        let row = |v: &mut View, cv: &mut Canvas, y: f32, key: &str, hit: Hit, t: f32| {
            let rr = (x0 - 8.0, y, inner + 16.0, 40.0);
            widgets::highlight(cv, rr, 10.0, 0.05, v.fx.get(hit));
            v.text.draw(cv, i18n::tn("lite.settings", key), x0, y + 25.0, 14.0, Weight::Regular, c("panel.label"));
            widgets::switch(cv, x0 + inner - 40.0, y + 9.0, t);
            v.body_hits.push((rr, hit));
        };

        // Dock.
        section(self, cv, y, "dock");
        y += 22.0;
        let t = self.switches[0].value();
        row(self, cv, y, "show_dock", Hit::Toggle(Switch::Dock), t);
        y += 42.0;
        let t = self.switches[1].value();
        row(self, cv, y, "intellihide", Hit::Toggle(Switch::Intellihide), t);
        y += 42.0;
        self.text.draw(cv, i18n::t("lite.settings.icon_size"), x0, y + 25.0, 14.0, Weight::Regular, c("panel.label"));
        let seg_w = 78.0;
        let sx = x0 + inner - 3.0 * seg_w;
        fill_rrect(cv, sx, y + 6.0, 3.0 * seg_w, 28.0, 14.0, c("control.segment"));
        for (i, key) in ["small", "medium", "large"].iter().enumerate() {
            let sr = (sx + i as f32 * seg_w, y + 6.0, seg_w, 28.0);
            if self.settings.dock_size == i {
                fill_rrect(cv, sr.0 + 2.0, sr.1 + 2.0, sr.2 - 4.0, sr.3 - 4.0, 12.0, c("control.segment_selected"));
            } else {
                widgets::highlight(cv, (sr.0 + 2.0, sr.1 + 2.0, sr.2 - 4.0, sr.3 - 4.0), 12.0, n("panel.hover"), self.fx.get(Hit::Size(i)));
            }
            let label = i18n::tn("lite.settings", key);
            let lw = self.text.width(label, 13.0, Weight::Regular);
            self.text.draw(cv, label, (sr.0 + (seg_w - lw) / 2.0).round(), sr.1 + 19.0, 13.0, Weight::Regular, c("panel.label"));
            self.body_hits.push((sr, Hit::Size(i)));
        }
        y += 52.0;

        // Background.
        section(self, cv, y, "background");
        y += 24.0;
        if self.thumbs.is_empty() {
            self.thumbs = (0..wallpaper::PRESETS.len())
                .filter_map(|k| {
                    let mut t = Pixmap::new(96, 54)?;
                    wallpaper::paint(&mut t, k, false);
                    Some(t)
                })
                .collect();
        }
        for i in 0..wallpaper::PRESETS.len() {
            let sw = (x0 + i as f32 * 110.0, y, 96.0, 54.0);
            if let Some(thumb) = self.thumbs.get(i) {
                cv.draw_pixmap(sw.0 as i32, sw.1 as i32, thumb.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            }
            let ring = self.ring(Hit::Wallpaper(i), self.settings.wallpaper == i);
            frame(cv, sw, ring);
            let label = i18n::tn("lite.settings", wallpaper::NAMES[i]);
            self.text.draw(cv, label, sw.0, sw.1 + sw.3 + 17.0, 12.0, Weight::Regular, dim());
            self.body_hits.push(((sw.0, sw.1, sw.2, sw.3 + 22.0), Hit::Wallpaper(i)));
        }
        y += 54.0 + 32.0;

        // Appearance: the icon set, with a few of its glyphs, and the accent tint
        // (LiteAura's Settings > Appearance).
        section(self, cv, y, "appearance");
        y += 22.0;
        self.text.draw(cv, i18n::t("lite.settings.icon_set"), x0, y + 16.0, 14.0, Weight::Regular, c("panel.label"));
        y += 28.0;
        self.refresh_previews();
        let chosen = icon_set();
        let gap = 14.0;
        let tw = ((inner - 2.0 * gap) / 3.0).floor();
        let th = 44.0;
        for i in 0..icon::SETS.len() {
            let tile = (x0 + i as f32 * (tw + gap), y, tw, th);
            fill_rrect(cv, tile.0, tile.1, tile.2, tile.3, 10.0, c("panel.tile"));
            let n = PREVIEW.len() as f32;
            let step = (PREVIEW_PX as f32 + 8.0).min((tw - 16.0) / n);
            let gx = tile.0 + (tw - step * n) / 2.0 + (step - PREVIEW_PX as f32) / 2.0;
            for (j, pm) in self.previews[i].iter().enumerate() {
                if let Some(pm) = pm {
                    let px = (gx + j as f32 * step).round() as i32;
                    let py = (tile.1 + (th - PREVIEW_PX as f32) / 2.0).round() as i32;
                    blend_pixmap_px(cv, pm.as_ref(), 0, 0, pm.width(), pm.height(), px, py);
                }
            }
            let ring = self.ring(Hit::IconSet(i), chosen == i);
            frame(cv, tile, ring);
            let label = i18n::tn("lite.settings.iconset", icon::SETS[i]);
            self.text.draw_fit(cv, label, tile.0, tile.1 + th + 17.0, 12.0, Weight::Regular, dim(), tw);
            self.body_hits.push(((tile.0, tile.1, tile.2, tile.3 + 22.0), Hit::IconSet(i)));
        }
        y += th + 30.0;
        let t = self.switches[2].value();
        row(self, cv, y, "tinted_icons", Hit::Toggle(Switch::Tint), t);
        y += 42.0 + 10.0;

        // The AI button (LiteAura's Settings > Appearance, voice bar): a live
        // preview, then its plate, effect, what it reacts to and its roundness.
        y = self.paint_orb(cv, x0, inner, y);
        // The assistant's models: the Assistant page (LiteAura's Settings › Assistant).
        let rr = (x0 - 8.0, y - 6.0, inner + 16.0, 44.0);
        widgets::highlight(cv, rr, 10.0, 0.05, self.fx.get(Hit::Assistant));
        icon::draw(cv, "ui/brain", x0 + 10.0, rr.1 + 22.0, 20.0, fg());
        let label = i18n::t("settings.section.assistant.desc");
        let lw = self.text.draw_fit(cv, label, x0 + 32.0, rr.1 + 27.0, 14.0, Weight::Regular, c("panel.label"), inner - 120.0) - (x0 + 32.0);
        let room = inner - 32.0 - lw - 40.0;
        if room > 40.0 && !self.ai_summary.is_empty() {
            let sw = self.text.width(&self.ai_summary, 12.5, Weight::Regular).min(room);
            self.text.draw_fit(cv, &self.ai_summary, x0 + inner - 24.0 - sw, rr.1 + 27.0, 12.5, Weight::Regular, dim(), room);
        }
        icons::chevron_right(cv, x0 + inner - 8.0, rr.1 + 22.0, 18.0, dim());
        self.body_hits.push((rr, Hit::Assistant));
        y += 44.0 + 4.0;
        // Listening and speaking: the Voice page (LiteAura's Settings › Voice).
        let rr = (x0 - 8.0, y - 6.0, inner + 16.0, 44.0);
        widgets::highlight(cv, rr, 10.0, 0.05, self.fx.get(Hit::Voice));
        icon::draw(cv, "ui/mic", x0 + 10.0, rr.1 + 22.0, 20.0, fg());
        let label = i18n::t("settings.section.voice.desc");
        let lw = self.text.draw_fit(cv, label, x0 + 32.0, rr.1 + 27.0, 14.0, Weight::Regular, c("panel.label"), inner - 120.0) - (x0 + 32.0);
        let room = inner - 32.0 - lw - 40.0;
        if room > 40.0 && !self.vc_summary.is_empty() {
            let sw = self.text.width(&self.vc_summary, 12.5, Weight::Regular).min(room);
            self.text.draw_fit(cv, &self.vc_summary, x0 + inner - 24.0 - sw, rr.1 + 27.0, 12.5, Weight::Regular, dim(), room);
        }
        icons::chevron_right(cv, x0 + inner - 8.0, rr.1 + 22.0, 18.0, dim());
        self.body_hits.push((rr, Hit::Voice));
        y += 44.0 + 8.0;

        // Remote access: the Tailscale page.
        self.text.draw(cv, i18n::t("settings.section.remote"), x0, y + 12.0, 12.0, Weight::Medium, c("panel.section"));
        y += 22.0;
        let rr = (x0 - 8.0, y, inner + 16.0, 44.0);
        widgets::highlight(cv, rr, 10.0, 0.05, self.fx.get(Hit::Tailscale));
        icon::draw(cv, "ui/globe", x0 + 10.0, y + 22.0, 20.0, fg());
        self.text.draw(cv, i18n::t("settings.remote.ts.program"), x0 + 32.0, y + 27.0, 14.0, Weight::Regular, c("panel.label"));
        if let Some(sum) = self.ts.summary() {
            let lw = self.text.width(i18n::t("settings.remote.ts.program"), 14.0, Weight::Regular);
            let room = inner - 32.0 - lw - 40.0;
            let sw = self.text.width(&sum, 12.5, Weight::Regular).min(room);
            self.text.draw_fit(cv, &sum, x0 + inner - 24.0 - sw, y + 27.0, 12.5, Weight::Regular, dim(), room);
        }
        icons::chevron_right(cv, x0 + inner - 8.0, y + 22.0, 18.0, dim());
        self.body_hits.push((rr, Hit::Tailscale));
        y += 44.0 + 14.0;

        // Apps in the dock: every app, the pinned ones marked.
        section(self, cv, y, "dock_apps");
        y += 24.0;
        let cell = 64.0;
        let cols = ((inner + 8.0) / cell).floor().max(1.0) as usize;
        for i in 0..self.apps.len() {
            let (col, rr) = (i % cols, i / cols);
            let (cx, cy) = (x0 + col as f32 * cell, y + rr as f32 * (cell + 4.0));
            let tile = (cx, cy, cell - 8.0, cell - 8.0);
            self.body_hits.push((tile, Hit::Pin(i)));
            if !cv.visible(tile.0, tile.1, tile.2, tile.3) {
                continue;
            }
            let pinned = self.settings.pinned.contains(&self.apps[i].id);
            if pinned {
                fill_rrect(cv, tile.0, tile.1, tile.2, tile.3, 12.0, c("panel.pinned"));
            } else {
                widgets::highlight(cv, tile, 12.0, n("panel.hover"), self.fx.get(Hit::Pin(i)));
            }
            let name = self.apps[i].name.clone();
            app_icon(cv, &mut self.text, Some(&self.apps[i]), &name, cx + 8.0, cy + 8.0, cell - 24.0);
            if pinned {
                let (kx, ky) = (tile.0 + tile.2 - 6.0, tile.1 + 6.0);
                fill_circle(cv, kx, ky, 6.0, accent());
                icons::check(cv, kx, ky, 11.0, c("panel.check"));
            }
        }
        let rows = self.apps.len().div_ceil(cols);
        y + rows as f32 * (cell + 4.0)
    }

    /// The AI button's section, from `y`; returns where it ends.
    fn paint_orb(&mut self, cv: &mut Canvas, x0: f32, inner: f32, mut y: f32) -> f32 {
        self.text.draw(cv, i18n::t("lite.settings.assistant"), x0, y + 12.0, 12.0, Weight::Medium, c("panel.section"));
        y += 24.0;
        // The preview: the button on a strip like the dock.
        let strip = (x0, y, inner, ORB_PREVIEW + 20.0);
        fill_rrect(cv, strip.0, strip.1, strip.2, strip.3, 14.0, c("panel.tile"));
        let r = ((x0 + (inner - ORB_PREVIEW) / 2.0).round(), (y + 10.0).round(), ORB_PREVIEW, ORB_PREVIEW);
        self.orb.resize(r.2, r.3, now_ms());
        self.orb.paint(cv, r, now_ms());
        self.orb_at = Some(r);
        y += strip.3 + 8.0;
        let seg_w = 78.0;
        let choices = |v: &mut View, cv: &mut Canvas, y: f32, label: &str, words: &[&str], prefix: &str, key: &str, hit: fn(usize) -> Hit| {
            v.text.draw(cv, i18n::tn("lite.settings", label), x0, y + 25.0, 14.0, Weight::Regular, c("panel.label"));
            let n = words.len() as f32;
            let w = (seg_w * n).min(inner - 160.0);
            let sel = choice_index(key, words);
            let labels: Vec<&str> = words.iter().map(|wd| i18n::tn(prefix, wd)).collect();
            let fx = &v.fx;
            let rects = widgets::segmented(cv, &mut v.text, (x0 + inner - w, y + 6.0, w, 28.0), &labels, sel, |i| fx.get(hit(i)));
            for (i, sr) in rects.into_iter().enumerate() {
                v.body_hits.push((sr, hit(i)));
            }
        };
        choices(self, cv, y, "orb_style", orb::STYLES, "lite.settings.orb.style", "orb.style", Hit::OrbStyle);
        y += 42.0;
        choices(self, cv, y, "orb_effect", Effect::NAMES, "lite.settings.orb.effect", "orb.effect", Hit::OrbEffect);
        y += 42.0;
        choices(self, cv, y, "orb_react", React::NAMES, "lite.settings.orb.react", "orb.react", Hit::OrbReact);
        y += 42.0;
        // Roundness: a slider, written to the theme when let go.
        self.text.draw(cv, i18n::t("lite.settings.orb_radius"), x0, y + 25.0, 14.0, Weight::Regular, c("panel.label"));
        let w = (seg_w * 4.0).min(inner - 160.0);
        let (sx0, sx1) = (x0 + inner - w + 8.0, x0 + inner - 8.0);
        self.radius_track = (sx0, sx1);
        let v = self.radius_drag.unwrap_or_else(orb_radius);
        widgets::slider(cv, sx0, sx1, y + 20.0, v, true);
        self.body_hits.push(((sx0 - 8.0, y, sx1 - sx0 + 16.0, 40.0), Hit::OrbRadius));
        y + 42.0 + 10.0
    }

    /// The roundness under the pointer at `x` (0..1).
    fn radius_at(&self, x: f32) -> f32 {
        let (a, b) = self.radius_track;
        ((x - a) / (b - a).max(1.0)).clamp(0.0, 1.0)
    }

    /// The preview with the roundness being dragged.
    fn preview_radius(&mut self, v: f32) {
        self.radius_drag = Some(v);
        let mut look = *self.orb.look();
        look.roundness = (v * 50.0).round() / 100.0;
        self.orb.set_look(look);
    }

    /// The ring around a chosen or hovered thumbnail.
    fn ring(&self, hit: Hit, chosen: bool) -> Option<lite_ui::tiny_skia::Color> {
        let hv = self.fx.get(hit);
        if chosen {
            Some(accent())
        } else if hv > 0.004 {
            Some(lite_ui::color::fade(c("panel.ring_hover"), hv))
        } else {
            None
        }
    }

    /// Draws each set's preview glyphs once per theme (the set, tint and accent
    /// show in them).
    fn refresh_previews(&mut self) {
        let g = theme::generation();
        if self.previews.len() == icon::SETS.len() && self.previews_gen == g {
            return;
        }
        self.previews_gen = g;
        let ink = fg();
        self.previews = icon::SETS.iter().map(|set| PREVIEW.iter().map(|n| icon::preview(set, n, PREVIEW_PX, ink)).collect()).collect();
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if self.ts.dialog.is_some() || self.ai.dialog.is_some() || self.vc.dialog.is_some() {
            // Only the dialog's buttons take the pointer while it is open.
            return self.hits.iter().find(|(r, h)| matches!(h, Hit::DialogCancel | Hit::DialogOk) && inside(*r, x, y)).map(|(_, h)| *h);
        }
        if let Some((_, h)) = self.hits.iter().find(|(r, _)| inside(*r, x, y)) {
            return Some(*h);
        }
        if !inside(self.body, x, y) {
            return None;
        }
        self.body_hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn switch_on(&self, s: Switch) -> bool {
        match s {
            Switch::Dock => self.settings.dock,
            Switch::Intellihide => self.settings.intellihide,
            Switch::Tint => theme::current().flag("icons.tint"),
        }
    }

    fn sync_switches(&mut self, animate: bool) {
        for (i, s) in SWITCHES.into_iter().enumerate() {
            let v = if self.switch_on(s) { 1.0 } else { 0.0 };
            if animate {
                self.switches[i].to(v, anim::NORMAL, Ease::OutCubic);
            } else {
                self.switches[i].set(v);
            }
        }
    }
}

/// A 2 px ring around `r`.
fn frame(cv: &mut Canvas, r: R, color: Option<lite_ui::tiny_skia::Color>) {
    let Some(color) = color else { return };
    let mut pb = PathBuilder::new();
    if let Some(rect) = Rect::from_xywh(r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0) {
        pb.push_rect(rect);
    }
    if let Some(p) = pb.finish() {
        cv.stroke_path(&p, &solid(color), &Stroke { width: 2.0, ..Stroke::default() }, Transform::identity(), None);
    }
}

struct SettingsPanel {
    ov: Overlay,
    v: View,
    fx_running: bool,
}

impl SettingsPanel {
    fn open(&mut self, cx: &mut Cx<Self>) {
        if !self.ov.is_open() {
            self.v.settings = Settings::load();
            self.v.apps = apps::load(i18n::language());
            self.v.sync_switches(false);
            self.v.fx.reset();
            self.ov.open(cx);
            self.v.ai_summary = assistant::summary_of(&lite_ai::Config::load());
            self.v.vc_summary = voice::summary_of(&lite_voice::Config::load());
            if self.v.page == Page::Voice {
                self.v.vc.show();
            }
            if self.v.page == Page::Tailscale {
                self.v.ts.show(None);
            }
            if self.v.page == Page::Assistant {
                self.v.ai.show();
            }
        }
    }

    fn close(&mut self, cx: &mut Cx<Self>) {
        self.ov.close(cx);
        self.v.ts.hidden();
        self.v.ai.hidden();
        self.v.vc.hidden();
    }

    /// Shows `page` (the Tailscale one with `target` when it is `Some`).
    fn show_page(&mut self, cx: &mut Cx<Self>, page: Page, target: Option<Option<lite_tailscale::Target>>) {
        if page != self.v.page {
            self.v.page = page;
            self.v.scroll.jump(0.0);
            self.v.fx.reset();
        }
        if page == Page::Tailscale {
            self.v.ts.show(target);
        } else {
            self.v.ts.hidden();
            self.v.ts.dialog = None;
        }
        if page == Page::Assistant {
            self.v.ai.show();
        } else {
            self.v.ai.hidden();
            self.v.ai.dialog = None;
            if let Some(s) = &self.v.ai.snap {
                self.v.ai_summary = assistant::summary_of(&s.cfg);
            }
        }
        if page == Page::Voice {
            self.v.vc.show();
        } else {
            self.v.vc.hidden();
            self.v.vc.dialog = None;
            self.v.vc_summary = voice::summary_of(&self.v.vc.cfg);
        }
        if let Some(id) = self.ov.id {
            cx.mark(id);
        }
    }

    /// `debug …` messages drive the panel for the screenshot tests (the
    /// headless compositor has no pointer): `click X Y`, `scroll DY`,
    /// `type TEXT`, `key enter|esc|backspace`.
    fn debug(&mut self, cx: &mut Cx<Self>, d: &str) {
        let Some(id) = self.ov.id.filter(|_| self.ov.is_open()) else { return };
        let mut w = d.split(' ');
        let verb = w.next().unwrap_or("");
        let num = |s: Option<&str>| s.and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        match verb {
            "click" => {
                let (x, y) = (num(w.next()), num(w.next()));
                App::pointer(self, cx, id, Pointer::Motion { x, y });
                App::pointer(self, cx, id, Pointer::Press { button: BTN_LEFT, x, y });
                App::pointer(self, cx, id, Pointer::Release { button: BTN_LEFT, x, y });
            }
            "scroll" => {
                let dy = num(w.next());
                if self.v.scroll.by(dy) {
                    cx.mark(id);
                }
            }
            "type" => {
                for ch in d["type".len()..].trim_start().chars() {
                    App::key(self, cx, Key { code: 0, ch: Some(ch), letter: None, ctrl: false, shift: false, alt: false });
                }
            }
            "key" => {
                let code = match w.next() {
                    Some("enter") => keys::code::ENTER,
                    Some("esc") => keys::code::ESC,
                    Some("backspace") => keys::code::BACKSPACE,
                    _ => return,
                };
                App::key(self, cx, Key { code, ch: None, letter: None, ctrl: false, shift: false, alt: false });
            }
            _ => {}
        }
    }

    /// The Tailscale page is on screen (its status is asked for).
    fn ts_visible(&self) -> bool {
        self.ov.is_open() && self.v.page == Page::Tailscale
    }

    /// The Assistant page is on screen (its state is asked for).
    fn ai_visible(&self) -> bool {
        self.ov.is_open() && self.v.page == Page::Assistant
    }

    /// The Voice page is on screen.
    fn vc_visible(&self) -> bool {
        self.ov.is_open() && self.v.page == Page::Voice
    }

    fn mark(&self, cx: &mut Cx<Self>) {
        if let Some(id) = self.ov.id {
            cx.mark(id);
        }
    }

    /// Saves the settings and tells the dock and the background.
    fn save(&mut self, cx: &mut Cx<Self>) {
        self.v.settings.save();
        bus::settings_changed();
        if let Some(id) = self.ov.id {
            cx.mark(id);
        }
    }

    fn click(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        if self.v.ts.dialog.is_some() {
            self.v.ts.dialog_press(&self.v.text, x, y);
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.ai.dialog.is_some() {
            self.v.ai.dialog_press(&self.v.text, x, y);
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.vc.dialog.is_some() {
            self.v.vc.dialog_press(x, y);
            self.v.fx.reset();
            return self.mark(cx);
        }
        let hit = self.v.hit_at(x, y);
        if self.v.ai.menu_open() && !matches!(hit, Some(Hit::Ai(AiHit::Item(_)))) {
            // A press beside an open menu closes it, and only that.
            self.v.ai.close_menu();
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.vc.menu_open() && !matches!(hit, Some(Hit::Vc(VHit::Item(_)))) {
            self.v.vc.close_menu();
            self.v.fx.reset();
            return self.mark(cx);
        }
        if !matches!(hit, Some(Hit::Ai(_))) && self.v.ai.click_elsewhere() {
            self.mark(cx);
        }
        if !matches!(hit, Some(Hit::Vc(_))) && self.v.vc.click_elsewhere() {
            self.mark(cx);
        }
        let s = &mut self.v.settings;
        match hit {
            Some(Hit::Close) => return self.close(cx),
            Some(Hit::Back) => return self.show_page(cx, Page::Main, None),
            Some(Hit::Tailscale) => return self.show_page(cx, Page::Tailscale, None),
            Some(Hit::Assistant) => return self.show_page(cx, Page::Assistant, None),
            Some(Hit::Voice) => return self.show_page(cx, Page::Voice, None),
            Some(Hit::Vc(h)) => {
                if self.v.vc.click(h, &self.v.text, x, self.v.win) {
                    self.v.fx.reset();
                    self.mark(cx);
                }
                return;
            }
            Some(Hit::Ai(h)) => {
                if self.v.ai.click(h, &self.v.text, x, self.v.win) {
                    self.v.fx.reset();
                    self.mark(cx);
                }
                return;
            }
            Some(Hit::Ts(h)) => {
                match self.v.ts.click(h, &self.v.text, self.v.win) {
                    TsEffect::Close => self.close(cx),
                    TsEffect::Repaint => self.mark(cx),
                    TsEffect::None => {}
                }
                return;
            }
            Some(Hit::DialogCancel | Hit::DialogOk) => return,
            Some(Hit::Theme) => {
                // The editor opens and, as a panel, closes this one.
                bus::send_or_start(bus::THEME, "open");
                return;
            }
            Some(Hit::IconSet(i)) => {
                set_theme_key("icons.set", Value::String(icon::SETS[i].to_string()));
                return;
            }
            Some(Hit::OrbStyle(i)) => return set_theme_key("orb.style", Value::String(orb::STYLES[i].into())),
            Some(Hit::OrbEffect(i)) => return set_theme_key("orb.effect", Value::String(Effect::NAMES[i].into())),
            Some(Hit::OrbReact(i)) => return set_theme_key("orb.react", Value::String(React::NAMES[i].into())),
            Some(Hit::OrbRadius) => {
                let v = self.v.radius_at(x);
                self.v.preview_radius(v);
                if let Some(id) = self.ov.id {
                    cx.mark(id);
                }
                return;
            }
            Some(Hit::Toggle(Switch::Tint)) => {
                set_theme_key("icons.tint", Value::Bool(!theme::current().flag("icons.tint")));
                return;
            }
            Some(Hit::Toggle(Switch::Dock)) => s.dock = !s.dock,
            Some(Hit::Toggle(Switch::Intellihide)) => s.intellihide = !s.intellihide,
            Some(Hit::Size(i)) => s.dock_size = i,
            Some(Hit::Wallpaper(i)) => s.wallpaper = i,
            Some(Hit::Pin(i)) => {
                let id = self.v.apps[i].id.clone();
                s.toggle_pin(&id);
            }
            None => {
                if !self.v.panel.is_some_and(|r| inside(r, x, y)) {
                    self.close(cx);
                }
                return;
            }
        }
        self.v.sync_switches(true);
        self.save(cx);
    }
}

impl App for SettingsPanel {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let v = &mut self.v;
        self.ov.paint(cv, |cv| v.paint(cv));
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if !self.ov.is(id) || !self.ov.is_open() {
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if self.v.radius_drag.is_some() {
                    let v = self.v.radius_at(x);
                    self.v.preview_radius(v);
                    cx.mark(id);
                    return;
                }
                let h = self.v.hit_at(x, y);
                self.v.fx.hover(h);
            }
            Pointer::Release { button: BTN_LEFT, .. } => {
                // The roundness let go: into the theme (one write, not one per move).
                if let Some(v) = self.v.radius_drag.take() {
                    set_theme_key("orb.radius", Value::from((v * 50.0).round()));
                }
            }
            Pointer::Leave => {
                self.v.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => self.click(cx, x, y),
            Pointer::Scroll { dy } if self.v.ai.menu_open() => {
                if self.v.ai.scroll_menu(dy) {
                    cx.mark(id);
                }
            }
            Pointer::Scroll { dy } if self.v.vc.menu_open() => {
                if self.v.vc.scroll_menu(dy) {
                    cx.mark(id);
                }
            }
            Pointer::Scroll { dy } if self.v.scroll.by(dy) => cx.mark(id),
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if self.v.ts.key(k) {
            return self.mark(cx);
        }
        if self.v.page == Page::Assistant && self.v.ai.key(k) {
            return self.mark(cx);
        }
        if self.v.page == Page::Voice && self.v.vc.key(k) {
            return self.mark(cx);
        }
        if k.code == keys::code::ESC {
            if self.v.page != Page::Main {
                self.show_page(cx, Page::Main, None);
            } else {
                self.close(cx);
            }
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if let Some(d) = msg.strip_prefix("debug ") {
            return self.debug(cx, d);
        }
        // The voice daemon's answers to the Voice page.
        if msg.starts_with("voice ") {
            let visible = self.vc_visible();
            if self.v.vc.message(msg, visible) && self.ov.is_open() {
                self.mark(cx);
            }
            return;
        }
        if let Some(rest) = msg.strip_prefix("tailscale") {
            // `tailscale [PORT[:HTTPS_PORT][/PATH]]`: the page, for that app's port.
            let target = Some(rest.trim()).filter(|t| !t.is_empty()).map(lite_tailscale::Target::parse);
            self.open(cx);
            return self.show_page(cx, Page::Tailscale, target);
        }
        match msg {
            "assistant" => {
                self.open(cx);
                self.show_page(cx, Page::Assistant, None);
            }
            "voice" => {
                self.open(cx);
                self.show_page(cx, Page::Voice, None);
            }
            "open" => self.open(cx),
            "close" => self.close(cx),
            "toggle" if self.ov.is_open() => self.close(cx),
            "toggle" => self.open(cx),
            "reload" if self.ov.is_open() => {
                // Pins changed from the dock or the launcher while open.
                let s = Settings::load();
                if s != self.v.settings {
                    self.v.settings = s;
                    self.v.sync_switches(true);
                    if let Some(id) = self.ov.id {
                        cx.mark(id);
                    }
                }
            }
            _ => {}
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        // An icon key written here (or by lite-theme) slides its switch.
        self.v.sync_switches(true);
        self.v.orb.sync_theme();
        cx.mark_all();
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.ov.tick(cx);
        let now = Instant::now();
        if self.ts_visible() {
            self.v.ts.tick(now);
        }
        if self.ai_visible() {
            self.v.ai.tick(now);
        }
        for toast in [&mut self.v.ts.toast, &mut self.v.ai.toast, &mut self.v.vc.toast] {
            if toast.expire(now) {
                if let (Some(id), Some(r)) = (self.ov.id, toast.rect) {
                    cx.mark_area(id, r);
                }
            }
        }
        let running = self.v.fx.running();
        let switching = self.v.switches.iter().any(Anim::running) || self.v.ai.animating();
        let scrolling = self.v.scroll.running();
        self.fx_running = !running.is_empty() || switching || scrolling;
        // The AI button's preview plays only while it shows in the open panel.
        let shows = self.ov.is_open() && self.v.orb_at.is_some_and(|r| lite_ui::overlaps(r, self.v.body));
        self.v.orb.set_paused(!shows);
        if self.v.orb.tick(now_ms()) {
            if let (Some(id), Some(r)) = (self.ov.id.filter(|_| shows && !self.ov.cpu_fade()), self.v.orb_at) {
                // Inside the scrolled body only.
                let a = self.v.orb.area(r);
                let b = self.v.body;
                let x0 = a.0.max(b.0);
                let y0 = a.1.max(b.1);
                let x1 = (a.0 + a.2).min(b.0 + b.2);
                let y1 = (a.1 + a.3).min(b.1 + b.3);
                if x1 > x0 && y1 > y0 {
                    cx.mark_area(id, (x0, y0, x1 - x0, y1 - y0));
                }
            }
        }
        if let Some(id) = self.ov.id.filter(|_| self.ov.is_open() && !self.ov.cpu_fade()) {
            if scrolling {
                cx.mark(id);
                return;
            }
            let moving = |h: Hit| {
                running.contains(&h) || SWITCHES.iter().enumerate().any(|(i, s)| h == Hit::Toggle(*s) && self.v.switches[i].running()) || (h == Hit::Ai(AiHit::Enabled) && self.v.ai.animating())
            };
            for (r, h) in &self.v.hits {
                if moving(*h) {
                    cx.mark_area(id, lite_ui::geom::inflate(*r, 2.0));
                }
            }
            for (r, h) in &self.v.body_hits {
                // Marks of the scrolled body stay inside it.
                let r = lite_ui::geom::inflate(*r, 2.0);
                if moving(*h) && lite_ui::overlaps(r, self.v.body) {
                    cx.mark_area(id, r);
                }
            }
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.ov.is(id) && (self.ov.animating() || self.fx_running || self.v.orb.animating())
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = now_ms();
        let orb = self.v.orb.deadline(now).filter(|_| self.v.orb.animating()).map(|t| Duration::from_micros(((t - now).max(0.0) * 1000.0) as u64 + 500));
        let at = Instant::now();
        let poll = self.v.ts.deadline().filter(|_| self.ts_visible());
        let ai_poll = self.v.ai.deadline().filter(|_| self.ai_visible());
        let toast = self.v.ts.toast.deadline();
        let ai_toast = self.v.ai.toast.deadline();
        let vc_toast = self.v.vc.toast.deadline();
        let ts = [poll, ai_poll, toast, ai_toast, vc_toast].into_iter().flatten().min().map(|t| t.saturating_duration_since(at) + Duration::from_millis(5));
        [orb, ts].into_iter().flatten().min()
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        let mut v = self.v.ts.fds();
        v.extend(self.v.ai.fds());
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        // The Tailscale page's descriptors first, then the Assistant page's.
        let ts = self.v.ts.fds().len();
        let changed = if index < ts {
            let visible = self.ts_visible();
            self.v.ts.fd_ready(index, visible)
        } else {
            let visible = self.ai_visible();
            self.v.ai.fd_ready(index - ts, visible)
        };
        if changed && self.ov.is_open() {
            self.mark(cx);
        }
    }
}

fn main() {
    let arg = std::env::args().nth(1);
    if arg.as_deref() == Some(lite_tailscale::daemon::FLAG) {
        std::process::exit(lite_tailscale::daemon::run());
    }
    if arg.as_deref() == Some(lite_ai::ollama::daemon::FLAG) {
        std::process::exit(lite_ai::ollama::daemon::run());
    }
    if arg.as_deref() == Some("assistant") && bus::send(bus::SETTINGS, "assistant") {
        return;
    }
    if arg.as_deref() == Some("voice") && bus::send(bus::SETTINGS, "voice") {
        return;
    }
    // `lite-settings tailscale [TARGET]` (one argument or two).
    let ts_msg = arg.as_deref().filter(|a| a.split_whitespace().next() == Some("tailscale")).map(|a| {
        let rest: Vec<String> = std::env::args().skip(2).collect();
        format!("{a} {}", rest.join(" ")).trim().to_string()
    });
    if let Some(m) = &ts_msg {
        if bus::send(bus::SETTINGS, m) {
            return;
        }
    }
    // Model lists of HTTPS endpoints (the chat does without: it uses curl).
    lite_ai::http::enable_https();
    // The shell theme keys and built-in themes, before anything draws.
    lite_core::theme::init();
    i18n::load("lite-settings", include_str!("../i18n/en.json"));
    let ai_msg = arg.as_deref() == Some("assistant");
    let vc_msg = arg.as_deref() == Some("voice");
    let start_open = ts_msg.is_none() && !ai_msg && !vc_msg && bus::panel_command_line(bus::SETTINGS);
    app::run(bus::SETTINGS, |cx: &mut Cx<SettingsPanel>| {
        let mut p = SettingsPanel {
            ov: Overlay::new("lite-settings", "panel.settings_backdrop"),
            v: View {
                text: Text::new(),
                settings: Settings::load(),
                apps: Vec::new(),
                hits: Vec::new(),
                body_hits: Vec::new(),
                panel: None,
                body: (0.0, 0.0, 0.0, 0.0),
                scroll: Scroll::default(),
                fx: Fades::default(),
                switches: [Anim::new(0.0), Anim::new(0.0), Anim::new(0.0)],
                thumbs: Vec::new(),
                previews: Vec::new(),
                previews_gen: 0,
                orb: Orb::demo(),
                orb_at: None,
                radius_track: (0.0, 1.0),
                radius_drag: None,
                win: (0.0, 0.0),
                page: Page::Main,
                ts: tailscale::Page::default(),
                ai: assistant::Page::default(),
                ai_summary: String::new(),
                vc: voice::Page::default(),
                vc_summary: String::new(),
            },
            fx_running: false,
        };
        if start_open {
            p.open(cx);
        }
        if let Some(m) = &ts_msg {
            p.message(cx, m);
        }
        if ai_msg {
            p.message(cx, "assistant");
        }
        if vc_msg {
            p.message(cx, "voice");
        }
        p
    });
}
