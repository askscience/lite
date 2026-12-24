//! The pages of the shell's own settings, drawn as groups of rows
//! (`lite_ui::layout`): Appearance, Desktop, Display, Sound, Network (with the
//! Tailscale assistant), Language and region, Updates, About. Every row's
//! title is an i18n key, recorded in `View::marks` where it is drawn so the
//! search can bring it into view.

use lite_core::settings::{WindowMenu, GAP_DEFAULT, GAP_MAX};
use lite_core::theme::{accent, app_icon, c, dim, fg, n};
use lite_core::wallpaper;
use lite_ui::canvas::{blend_pixmap_px, fill_circle, fill_rrect, paint as solid};
use lite_ui::dots::{now_ms, Effect, React};
use lite_ui::field::CONTROL_H;
use lite_ui::layout::{self, Placed, Pos, Row, GROUP_GAP, PAD_X};
use lite_ui::tiny_skia::{PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, Transform};
use lite_ui::widgets::{self, SWITCH_H, SWITCH_W};
use lite_ui::menu::Select;
use lite_ui::{i18n, icon, icons, orb, theme, Canvas, Weight, R};

use crate::{Hit, MenuKind, Slider, Switch, View, LANGUAGES, SWITCHES};

/// The glyphs a set's preview shows: app identities, a folder, a line icon.
const PREVIEW: [&str; 4] = ["apps/notes", "ui/folder", "apps/calendar", "ui/settings"];
const PREVIEW_PX: u32 = 22;
/// Size of the AI button in the preview (the dock's medium icons).
const ORB_PREVIEW: f32 = 44.0;
const SEG_MIN: f32 = 66.0;
/// The text sizes of the slider: the least, and how far it goes from there.
const TEXT_MIN: f32 = 0.8;
const TEXT_SPAN: f32 = 0.8;

/// The text size at `v` (0..1) of its slider, in steps of 0.05.
pub fn text_size_at(v: f32) -> f32 {
    ((TEXT_MIN + v * TEXT_SPAN) * 20.0).round() / 20.0
}

/// The theme choice's position in its list.
fn choice_index(key: &str, options: &[&str]) -> usize {
    let t = theme::current();
    options.iter().position(|o| *o == t.choice(key)).unwrap_or(0)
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

fn pct(v: f32) -> String {
    format!("{}%", (v * 100.0).round() as i32)
}

fn px(v: u32) -> String {
    format!("{v} px")
}

/// The gap at a position of its slider.
pub fn gap_at(v: f32) -> u32 {
    (v * GAP_MAX as f32).round() as u32
}

pub fn window_menu_key(m: WindowMenu) -> &'static str {
    match m {
        WindowMenu::Menubar => "settings.appearance.windowMenu.menubar",
        WindowMenu::Single => "settings.appearance.windowMenu.single",
        WindowMenu::Off => "settings.appearance.windowMenu.off",
    }
}

impl View {
    // ---------- row helpers ----------

    pub fn mark_row(&mut self, key: &'static str, r: R) {
        let base = self.body.1 - self.scroll.offset();
        self.marks.push((key, r.1 - base, r.3));
    }

    /// A row titled by `key` (its mark for the search) with `desc` and a
    /// control of `control` size; the caller paints the control.
    #[allow(clippy::too_many_arguments)]
    pub fn row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, key: &'static str, title: &str, desc: &str, control: (f32, f32), pos: Pos, hover: Option<Hit>) -> Placed {
        let row = Row { title, desc, control };
        let p = layout::place(&self.text, x, y, w, &row, &mut self.lines);
        let hv = hover.map_or(0.0, |h| self.fx.get(h));
        let found = self.found_value(key);
        let lines = std::mem::take(&mut self.lines);
        layout::paint_row(cv, &mut self.text, &p, &row, &lines, pos, hv, found);
        self.lines = lines;
        self.mark_row(key, p.r);
        p
    }

    #[allow(clippy::too_many_arguments)]
    pub fn switch_row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, key: &'static str, desc: &str, sw: Switch, pos: Pos) -> f32 {
        let hit = Hit::Toggle(sw);
        let p = self.row(cv, x, y, w, key, i18n::t(key), desc, (SWITCH_W, SWITCH_H), pos, Some(hit));
        let i = SWITCHES.iter().position(|s| *s == sw).unwrap_or(0);
        widgets::switch(cv, p.control.0, p.control.1, self.switches[i].value());
        self.body_hits.push((p.r, hit));
        y + p.r.3
    }

    #[allow(clippy::too_many_arguments)]
    fn seg_row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, key: &'static str, desc: &str, labels: &[&str], sel: usize, hit: fn(usize) -> Hit, pos: Pos) -> f32 {
        let widest = labels.iter().map(|l| self.text.width(l, 13.0, Weight::Regular) + 22.0).fold(SEG_MIN, f32::max);
        let sw = (widest * labels.len() as f32).min(w - 2.0 * PAD_X);
        let p = self.row(cv, x, y, w, key, i18n::t(key), desc, (sw, 30.0), pos, None);
        let fx = &self.fx;
        let rects = widgets::segmented(cv, &mut self.text, p.control, labels, sel, |i| fx.get(hit(i)));
        for (i, r) in rects.into_iter().enumerate() {
            self.body_hits.push((r, hit(i)));
        }
        y + p.r.3
    }

    /// A slider from 0 to 1 with its value read out beside it.
    #[allow(clippy::too_many_arguments)]
    pub fn slider_row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, key: &'static str, desc: &str, value: f32, s: Slider, readout: &str, pos: Pos) -> f32 {
        let cw = 260.0f32.min(w - 2.0 * PAD_X);
        let p = self.row(cv, x, y, w, key, i18n::t(key), desc, (cw, 28.0), pos, None);
        // The longest value there is: the track must not change while it is dragged.
        let rw = if readout.is_empty() { 0.0 } else { (self.text.width("000 ms", 12.5, Weight::Regular) + 6.0).max(44.0) };
        let (x0, x1) = (p.control.0 + 8.0, p.control.0 + p.control.2 - 8.0 - rw);
        let v = match self.drag {
            Some((d, v)) if d == s => v,
            _ => value,
        };
        widgets::slider(cv, x0, x1, p.control.1 + 14.0, v, true);
        if !readout.is_empty() {
            let shown = match self.drag {
                Some((d, _)) if d != s => readout.to_string(),
                None => readout.to_string(),
                Some((Slider::Gap, _)) => px(gap_at(v)),
                Some((Slider::TextSize, _)) => pct(text_size_at(v)),
                Some(_) => crate::input::readout(s, v).unwrap_or_else(|| pct(v)),
            };
            self.text.draw_right(cv, &shown, p.control.0 + p.control.2, p.control.1 + 19.0, 12.5, Weight::Regular, dim());
        }
        self.tracks[s as usize] = (x0, x1);
        self.body_hits.push(((x0 - 10.0, p.control.1, x1 - x0 + 20.0, p.control.3), Hit::Slider(s)));
        y + p.r.3
    }

    #[allow(clippy::too_many_arguments)]
    pub fn select_row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, key: &'static str, desc: &str, label: &str, hit: Hit, kind: MenuKind, pos: Pos) -> f32 {
        let cw = 240.0f32.min(w - 2.0 * PAD_X);
        let p = self.row(cv, x, y, w, key, i18n::t(key), desc, (cw, CONTROL_H), pos, None);
        let open = self.menu.as_ref().is_some_and(|m| m.1 == kind);
        Select::new(label).open(open).paint(cv, &mut self.text, p.control, self.fx.get(hit));
        self.select_rects[(kind == MenuKind::Language) as usize] = Some(p.control);
        self.body_hits.push((p.control, hit));
        y + p.r.3
    }

    /// A row that opens something: `value` (may be empty) and a chevron at the end.
    #[allow(clippy::too_many_arguments)]
    fn link_row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, key: &'static str, desc: &str, value: &str, hit: Hit, pos: Pos) -> f32 {
        let vw = if value.is_empty() { 0.0 } else { (self.text.width(value, 13.0, Weight::Regular) + 10.0).min(w * 0.4) };
        let p = self.row(cv, x, y, w, key, i18n::t(key), desc, (vw + 18.0, 20.0), pos, Some(hit));
        let cy = p.control.1 + 10.0;
        if vw > 0.0 {
            self.text.draw_fit(cv, value, p.control.0, cy + 4.5, 13.0, Weight::Regular, dim(), vw - 8.0);
        }
        icons::chevron_right(cv, p.control.0 + p.control.2 - 8.0, cy, 16.0, dim());
        self.body_hits.push((p.r, hit));
        y + p.r.3
    }

    /// A row that only says something: title and text.
    #[allow(clippy::too_many_arguments)]
    pub fn info_row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, key: &'static str, title: &str, desc: &str, pos: Pos) -> f32 {
        let p = self.row(cv, x, y, w, key, title, desc, (0.0, 0.0), pos, None);
        y + p.r.3
    }

    pub fn heading(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, key: &str) -> f32 {
        y + layout::heading(cv, &mut self.text, x, y, w, i18n::t(key))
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

    // ---------- Appearance ----------

    pub fn paint_appearance(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        let th = theme::current();
        // Theme and colours: the theme, its editor, the icons.
        y = self.heading(cv, x, y, w, "settings.appearance.themeColours");
        let base = th.base.clone();
        let name = self.rd.themes.iter().find(|t| t.id == base).map_or(base.clone(), |t| t.name.clone());
        y = self.select_row(cv, x, y, w, "settings.appearance.theme", "", &name, Hit::ThemeSelect, MenuKind::Theme, Pos::First);
        y = self.link_row(cv, x, y, w, "lite.settings.theme_editor", i18n::t("lite.settings.theme_editor.desc"), "", Hit::ThemeEditor, Pos::Middle);
        y = self.icon_sets(cv, x, y, w);
        y = self.switch_row(cv, x, y, w, "lite.settings.tinted_icons", "", Switch::Tint, Pos::Middle);
        let words = lite_ui::tint::STRENGTHS.iter().map(|k| i18n::tn("lite.settings.content_color", k)).collect::<Vec<_>>();
        let sel = choice_index("style.content_color", lite_ui::tint::STRENGTHS);
        y = self.seg_row(cv, x, y, w, "lite.settings.content_color", i18n::t("lite.settings.content_color.desc"), &words, sel, Hit::ContentColor, Pos::Middle);
        y = self.switch_row(cv, x, y, w, "lite.settings.reduced_motion", "", Switch::ReducedMotion, Pos::Last) + GROUP_GAP;

        // Glass and window surfaces.
        y = self.heading(cv, x, y, w, "settings.appearance.windowSurface");
        let labels = [i18n::t("settings.manifest.auto"), i18n::t("settings.manifest.on"), i18n::t("settings.manifest.off")];
        let sel = choice_index("style.blur", lite_ui::glass::BLUR);
        y = self.seg_row(cv, x, y, w, "settings.appearance.glassBlur", i18n::t("lite.settings.glass.desc"), &labels, sel, Hit::Blur, Pos::First);
        let op = th.num("style.window_opacity").clamp(0.5, 1.0);
        y = self.slider_row(cv, x, y, w, "settings.appearance.windowOpacity", i18n::t("lite.settings.window_opacity.desc"), (op - 0.5) / 0.5, Slider::Opacity, &pct(op), Pos::Last) + GROUP_GAP;

        // Background.
        y = self.wallpapers(cv, x, y, w) + GROUP_GAP;

        // The AI button (LiteAura's Settings › Appearance, voice bar).
        y = self.heading(cv, x, y, w, "lite.settings.orb_heading");
        y = self.orb_preview(cv, x, y, w);
        let seg = |v: &View, words: &[&str], prefix: &str| -> Vec<&'static str> {
            let _ = v;
            words.iter().map(|wd| i18n::tn(prefix, wd)).collect()
        };
        let styles = seg(self, orb::STYLES, "lite.settings.orb.style");
        y = self.seg_row(cv, x, y, w, "lite.settings.orb_style", "", &styles, choice_index("orb.style", orb::STYLES), Hit::OrbStyle, Pos::Middle);
        let effects = seg(self, Effect::NAMES, "lite.settings.orb.effect");
        y = self.seg_row(cv, x, y, w, "lite.settings.orb_effect", "", &effects, choice_index("orb.effect", Effect::NAMES), Hit::OrbEffect, Pos::Middle);
        let reacts = seg(self, React::NAMES, "lite.settings.orb.react");
        y = self.seg_row(cv, x, y, w, "lite.settings.orb_react", "", &reacts, choice_index("orb.react", React::NAMES), Hit::OrbReact, Pos::Middle);
        let radius = th.num("orb.radius") / 50.0;
        self.slider_row(cv, x, y, w, "lite.settings.orb_radius", "", radius, Slider::OrbRadius, &pct(radius), Pos::Last)
    }

    /// The icon set row: its title and one tile per set with a few glyphs.
    fn icon_sets(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        self.refresh_previews();
        let th = 44.0;
        let inner = w - 2.0 * PAD_X;
        let p = self.row(cv, x, y, w, "lite.settings.icon_set", i18n::t("lite.settings.icon_set"), "", (inner, th + 22.0), Pos::Middle, None);
        let chosen = choice_index("icons.set", icon::SETS);
        let gap = 12.0;
        let tw = ((inner - 2.0 * gap) / 3.0).floor();
        for i in 0..icon::SETS.len() {
            let tile = (p.control.0 + i as f32 * (tw + gap), p.control.1, tw, th);
            self.body_hits.push(((tile.0, tile.1, tile.2, tile.3 + 22.0), Hit::IconSet(i)));
            if !cv.visible(tile.0 - 3.0, tile.1 - 3.0, tile.2 + 6.0, tile.3 + 28.0) {
                continue;
            }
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
        }
        y + p.r.3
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

    fn wallpapers(&mut self, cv: &mut Canvas, x: f32, mut y: f32, w: f32) -> f32 {
        if self.thumbs.is_empty() {
            self.thumbs = (0..wallpaper::PRESETS.len())
                .filter_map(|k| {
                    let mut t = Pixmap::new(96, 54)?;
                    wallpaper::paint(&mut t, k, false);
                    Some(t)
                })
                .collect();
        }
        let own = self.settings.wallpaper;
        let kept = if wallpaper::is_picture(own) { Some(own) } else { self.kept };
        if self.picture.as_ref().map(|p| p.0) != kept {
            self.picture = kept.and_then(|k| {
                let mut t = Pixmap::new(96, 54)?;
                wallpaper::paint(&mut t, k, false);
                Some((k, t))
            });
        }
        // First the way to a picture of the user's, then the one kept, then the presets;
        // in as many rows as they take.
        let tiles: Vec<Option<usize>> = std::iter::once(None).chain(kept.map(Some)).chain((0..wallpaper::PRESETS.len()).map(Some)).collect();
        let inner = w - 2.0 * PAD_X;
        let (tw, th, gap) = (96.0, 54.0, 14.0);
        let cols = (((inner + gap) / (tw + gap)).floor() as usize).max(1);
        let step = th + 30.0;
        let rows = tiles.len().div_ceil(cols) as f32;
        let pos = if self.film { Pos::First } else { Pos::Only };
        let p = self.row(cv, x, y, w, "settings.appearance.background.heading", i18n::t("settings.appearance.background.heading"), "", (inner, rows * step - 8.0), pos, None);
        for (i, tile) in tiles.into_iter().enumerate() {
            let sw = (p.control.0 + (i % cols) as f32 * (tw + gap), p.control.1 + (i / cols) as f32 * step, tw, th);
            let hit = tile.map_or(Hit::Picture, Hit::Wallpaper);
            self.body_hits.push(((sw.0, sw.1, sw.2, sw.3 + 22.0), hit));
            let label = match tile {
                None => {
                    fill_rrect(cv, sw.0, sw.1, sw.2, sw.3, 4.0, c("panel.tile"));
                    icon::draw(cv, "ui/plus", sw.0 + sw.2 / 2.0, sw.1 + sw.3 / 2.0, 24.0, fg());
                    i18n::t("login.addPhoto")
                }
                Some(k) if wallpaper::is_picture(k) => i18n::t("background.yourImage"),
                Some(k) => i18n::tn("lite.settings", wallpaper::NAMES[k]),
            };
            let thumb = tile.and_then(|k| if wallpaper::is_picture(k) { self.picture.as_ref().map(|p| &p.1) } else { self.thumbs.get(k) });
            if let Some(t) = thumb {
                cv.draw_pixmap(sw.0 as i32, sw.1 as i32, t.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            }
            let ring = self.ring(hit, tile == Some(own));
            frame(cv, sw, ring);
            self.text.draw_fit(cv, label, sw.0, sw.1 + sw.3 + 17.0, 12.0, Weight::Regular, if tile.is_none() { fg() } else { dim() }, tw + 8.0);
        }
        y += p.r.3;
        if self.film {
            y = self.switch_row(cv, x, y, w, "settings.appearance.background.animated", "", Switch::WallpaperMoves, Pos::Last);
        }
        y
    }

    /// What there is of the user's wallpaper: the picture kept, and whether the one in
    /// use moves. True when that changed.
    pub fn read_wallpaper(&mut self) -> bool {
        let own = self.settings.wallpaper;
        let now = (wallpaper::kept(), wallpaper::is_picture(own) && wallpaper::film_file(own).exists());
        let was = (self.kept, self.film);
        (self.kept, self.film) = now;
        was != now
    }

    /// The AI button's live preview, on a strip like the dock.
    fn orb_preview(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        let h = ORB_PREVIEW + 24.0;
        layout::group_card(cv, (x, y, w, h), Pos::First);
        let r = ((x + (w - ORB_PREVIEW) / 2.0).round(), (y + 12.0).round(), ORB_PREVIEW, ORB_PREVIEW);
        self.orb.resize(r.2, r.3, now_ms());
        self.orb.paint(cv, r, now_ms());
        self.orb_at = Some(r);
        y + h
    }

    // ---------- Desktop ----------

    pub fn paint_desktop(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        // The windows: how they lie, the space between tiles, their menus in the bar.
        let layouts = [i18n::t("settings.desktop.mode.windows"), i18n::t("settings.desktop.mode.tiling")];
        y = self.seg_row(cv, x, y, w, "settings.desktop.layout", "", &layouts, self.settings.tiling as usize, Hit::Layout, Pos::First);
        let gap = self.settings.gap.unwrap_or(GAP_DEFAULT);
        y = self.slider_row(cv, x, y, w, "settings.desktop.gap", "", gap as f32 / GAP_MAX as f32, Slider::Gap, &px(gap), Pos::Middle);
        let menus = i18n::t(window_menu_key(self.settings.window_menu));
        y = self.select_row(cv, x, y, w, "hud.windowMenu", "", menus, Hit::WindowMenuSelect, MenuKind::WindowMenu, Pos::Last) + GROUP_GAP;

        y = self.heading(cv, x, y, w, "lite.settings.dock");
        y = self.switch_row(cv, x, y, w, "lite.settings.show_dock", "", Switch::Dock, Pos::First);
        y = self.switch_row(cv, x, y, w, "lite.settings.intellihide", i18n::t("settings.appearance.barHideHint"), Switch::Intellihide, Pos::Middle);
        let sizes = [i18n::t("lite.settings.small"), i18n::t("lite.settings.medium"), i18n::t("lite.settings.large")];
        y = self.seg_row(cv, x, y, w, "lite.settings.icon_size", "", &sizes, self.settings.dock_size, Hit::Size, Pos::Last) + GROUP_GAP;

        // Apps in the dock: every app, the pinned ones marked.
        let inner = w - 2.0 * PAD_X;
        let cell = 64.0;
        let cols = ((inner + 8.0) / cell).floor().max(1.0) as usize;
        let rows = self.apps.len().div_ceil(cols);
        let grid_h = rows as f32 * (cell + 4.0);
        let p = self.row(cv, x, y, w, "lite.settings.dock_apps", i18n::t("lite.settings.dock_apps"), i18n::t("lite.settings.dock_apps.desc"), (inner, grid_h), Pos::Only, None);
        for i in 0..self.apps.len() {
            let (col, rr) = (i % cols, i / cols);
            let (cx, cy) = (p.control.0 + col as f32 * cell, p.control.1 + rr as f32 * (cell + 4.0));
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
        y += p.r.3 + GROUP_GAP;

        y = self.paint_clipboard(cv, x, w, y) + GROUP_GAP;

        y = self.heading(cv, x, y, w, "widgets.title");
        y = self.link_row(cv, x, y, w, "lite.settings.widgets_edit", i18n::t("lite.settings.widgets_edit.desc"), "", Hit::WidgetsEdit, Pos::First);
        self.link_row(cv, x, y, w, "lite.settings.widgets_add", "", "", Hit::WidgetsAdd, Pos::Last)
    }

    // ---------- Display ----------

    pub fn paint_display(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        if self.rd.backlight.is_some() {
            let b = self.rd.brightness;
            y = self.slider_row(cv, x, y, w, "settings.power.screenBrightness", "", b, Slider::Brightness, &pct(b), Pos::Only);
        } else {
            y = self.info_row(cv, x, y, w, "settings.power.screenBrightness", i18n::t("settings.power.screenBrightness"), i18n::t("settings.power.screenBacklightUnavailable"), Pos::Only);
        }
        y += GROUP_GAP;
        // The text of every app: from 80% to 160% in steps of 5%.
        let k = theme::current().num("style.text_scale");
        y = self.slider_row(cv, x, y, w, "lite.settings.text_size", i18n::t("lite.settings.text_size.desc"), (k - TEXT_MIN) / TEXT_SPAN, Slider::TextSize, &pct(k), Pos::Only) + GROUP_GAP;
        y = self.paint_screens(cv, x, w, y) + GROUP_GAP;
        self.paint_lock(cv, x, w, y)
    }

    // ---------- Sound ----------

    pub fn paint_sound(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        match self.rd.volume {
            Some((v, _)) => {
                y = self.slider_row(cv, x, y, w, "touchbar.volume", "", v, Slider::Volume, &pct(v), Pos::First);
                y = self.switch_row(cv, x, y, w, "touchbar.mute.label", "", Switch::Mute, Pos::Middle);
            }
            None => {
                y = self.info_row(cv, x, y, w, "touchbar.volume", i18n::t("touchbar.volume"), i18n::t("lite.settings.no_mixer"), Pos::First);
            }
        }
        self.link_row(cv, x, y, w, "lite.settings.sound_devices", i18n::t("lite.settings.sound_devices.desc"), "", Hit::SoundDevices, Pos::Last)
    }

    // ---------- Network ----------

    pub fn paint_network(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        let wifi = match &self.rd.wifi {
            Some(ssid) => i18n::tf("lite.settings.wifi.on", &[("name", ssid)]),
            None => i18n::t("lite.settings.wifi.off").to_string(),
        };
        y = self.link_row(cv, x, y, w, "net.wifi", &wifi, "", Hit::Wifi, Pos::First);
        y = self.link_row(cv, x, y, w, "hud.bluetooth", i18n::t("lite.settings.bluetooth.desc"), "", Hit::Bluetooth, Pos::Last) + GROUP_GAP;
        // Remote access: LiteAura's Tailscale assistant.
        let hr = (x, y, w, layout::HEADING_H);
        self.mark_row("settings.remote.ts.program", hr);
        self.mark_row("settings.remote.publicUrl", hr);
        y = self.heading(cv, x, y, w, "settings.section.remote");
        let fx = &self.fx;
        let mut hits = Vec::new();
        let end = self.ts.paint(cv, &mut self.text, x, w, y, &|h| fx.get(Hit::Ts(h)), &mut hits);
        self.body_hits.extend(hits.into_iter().map(|(r, h)| (r, Hit::Ts(h))));
        end
    }

    // ---------- Assistant (the links under LiteAura's page) ----------

    pub fn paint_assistant_links(&mut self, cv: &mut Canvas, x: f32, w: f32, y: f32) -> f32 {
        let y = y + GROUP_GAP;
        let y = self.link_row(cv, x, y, w, "lite.settings.section.tools", i18n::t("lite.settings.section.tools.desc"), "", Hit::OpenTools, Pos::First);
        let sum = self.vc_summary.clone();
        self.link_row(cv, x, y, w, "settings.section.voice", i18n::t("settings.section.voice.desc"), &sum, Hit::OpenVoice, Pos::Last)
    }

    // ---------- Language and region ----------

    pub fn paint_language(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        let name_of = |code: &str| LANGUAGES.iter().find(|l| l.0 == code).map_or(code.to_string(), |l| l.1.to_string());
        let label = match i18n::chosen_language() {
            Some(code) => name_of(&code),
            None => format!("{} · {}", i18n::t("settings.manifest.auto"), name_of(&i18n::system_language())),
        };
        y = self.select_row(cv, x, y, w, "settings.system.interfaceLanguage", i18n::t("lite.settings.language.hint"), &label, Hit::LanguageSelect, MenuKind::Language, Pos::First);
        let place = if self.rd.place.is_empty() { i18n::t("settings.manifest.auto").to_string() } else { self.rd.place.clone() };
        self.link_row(cv, x, y, w, "lite.settings.weather_place", i18n::t("lite.settings.weather_place.desc"), &place, Hit::Place, Pos::Last)
    }

    // ---------- Updates ----------

    pub fn paint_updates(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        y = self.link_row(cv, x, y, w, "lite.settings.updates_check", i18n::t("lite.settings.updates_check.desc"), "", Hit::UpdatesCheck, Pos::First);
        self.link_row(cv, x, y, w, "lite.settings.store", i18n::t("lite.settings.store.desc"), "", Hit::Store, Pos::Last)
    }

    // ---------- About ----------

    pub fn paint_about(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        let rows = std::mem::take(&mut self.rd.about);
        let hw = rows.iter().take_while(|r| r.0 != "lite.settings.about.system").count();
        y = self.heading(cv, x, y, w, "lite.settings.about.hardware");
        for (i, &(key, ref value)) in rows[..hw].iter().enumerate() {
            y = self.info_row(cv, x, y, w, key, i18n::t(key), value, Pos::of(i, hw));
        }
        y += GROUP_GAP;
        y = self.heading(cv, x, y, w, "lite.settings.about.software");
        let sw = rows.len() - hw;
        for (i, &(key, ref value)) in rows[hw..].iter().enumerate() {
            y = self.info_row(cv, x, y, w, key, i18n::t(key), value, Pos::of(i, sw));
        }
        self.rd.about = rows;
        y
    }
}

/// What About shows: hardware first (up to the system row), then software.
pub fn about_rows() -> Vec<(&'static str, String)> {
    let m = lite_hw::machine();
    let gib = |b: u64| format!("{:.1} GB", b as f64 / (1u64 << 30) as f64);
    let tier = match m.tier {
        lite_hw::Tier::Minimal => "minimal",
        lite_hw::Tier::Mid => "mid",
        lite_hw::Tier::Strong => "strong",
        lite_hw::Tier::Gpu => "gpu",
    };
    let mut rows = vec![(
        "lite.settings.about.tier",
        format!("{} · {}", i18n::tn("lite.settings.tier", tier), i18n::tn("lite.settings.tier", &format!("{tier}.desc"))),
    )];
    let c = &m.cpu;
    let cores = i18n::tf("lite.settings.about.cores", &[("cores", &c.physical_cores.to_string()), ("threads", &c.threads.to_string())]);
    rows.push(("lite.settings.about.processor", if c.model.is_empty() { cores } else { format!("{} · {cores}", c.model) }));
    rows.push(("lite.settings.about.memory", gib(m.ram)));
    for g in &m.gpus {
        let mut s = if g.model.is_empty() { g.vendor.name().to_string() } else { g.model.clone() };
        if let Some(v) = g.vram.filter(|_| !g.integrated) {
            s.push_str(&format!(" · {}", gib(v)));
        }
        if !g.driver.is_empty() {
            s.push_str(&format!(" · {}", g.driver));
        }
        rows.push(("lite.settings.about.graphics", s));
    }
    let os = std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string())))
        .unwrap_or_else(|| "Linux".into());
    rows.push(("lite.settings.about.system", os));
    if let Ok(k) = std::fs::read_to_string("/proc/sys/kernel/osrelease") {
        rows.push(("lite.settings.about.kernel", k.trim().to_string()));
    }
    let compositor = if lite_ui::glass::swayfx() { "SwayFX" } else { "sway" };
    rows.push(("lite.settings.about.compositor", compositor.into()));
    rows.push(("plugins.infoVersion", format!("lite-settings {}", env!("CARGO_PKG_VERSION"))));
    rows
}
