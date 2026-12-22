//! The chrome: the tab strip with the window controls at its left, the
//! toolbar (back, forward, reload, the address bar with the shield and the
//! star, downloads, the menu), the find bar and the load progress line.
//!
//! Narrow windows (lite-ui's compact rule, 700 px) put everything on one row:
//! the controls, back, the address bar, a tab count that opens the tab list,
//! and the menu, which then also holds forward, reload, downloads and the star.

use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::chrome::{self, Control};
use lite_ui::color::fade;
use lite_ui::geom::inside;
use lite_ui::tabs::StripHit;
use lite_ui::{feedback, i18n, icon, theme, widgets, Canvas, Key, Weight, R};

use crate::ffi::{self, a};
use crate::popups::{self, PanelKind, Popup};
use crate::state::Browser;

pub const STRIP_H: f32 = 38.0;
pub const BAR_H: f32 = 44.0;
pub const FIND_H: f32 = 40.0;
const BTN: f32 = 32.0;
const FIELD_H: f32 = 32.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Ctl(Control),
    Tab(usize),
    TabClose(usize),
    TabAdd,
    Back,
    Forward,
    Reload,
    Address,
    Shield,
    Star,
    Downloads,
    Menu,
    TabCount,
    FindField,
    FindPrev,
    FindNext,
    FindClose,
    /// An empty part of the chrome: drags the window.
    Drag,
    // The start page.
    Bookmark(usize),
    News(usize),
    NewsRefresh,
    // Popups.
    Row(usize),
    RowButton(usize, u8),
    HeadButton,
    VaultField,
    VaultSubmit,
}

/// The height of the tab strip and toolbar (without the find bar).
pub fn chrome_height(b: &Browser) -> f32 {
    if b.compact() {
        BAR_H
    } else {
        STRIP_H + BAR_H
    }
}

fn bar_y(b: &Browser) -> f32 {
    if b.compact() {
        0.0
    } else {
        STRIP_H
    }
}

/// The y of the window controls' row.
fn controls_cy(b: &Browser) -> f32 {
    if b.compact() {
        BAR_H / 2.0
    } else {
        STRIP_H / 2.0
    }
}

/// The address bar's rectangle (window coordinates).
pub fn address_rect(b: &Browser) -> R {
    let y = bar_y(b) + (BAR_H - FIELD_H) / 2.0;
    let (x0, x1) = if b.compact() {
        (chrome::INSET + BTN + 4.0, b.w - 8.0 - 2.0 * (BTN + 4.0))
    } else {
        (8.0 + 3.0 * (BTN + 4.0) + 4.0, b.w - 8.0 - 2.0 * (BTN + 4.0))
    };
    (x0, y, (x1 - x0).max(80.0), FIELD_H)
}

/// The address bar's text area: the field less the shield and the star.
fn address_text_rect(b: &Browser) -> R {
    let r = address_rect(b);
    let icons = if b.compact() { 1.0 } else { 2.0 };
    (r.0, r.1, r.2 - icons * 28.0, r.3)
}

/// Lays the chrome out; returns its height.
pub fn layout(b: &mut Browser) -> f32 {
    b.hits.clear();
    let compact = b.compact();
    let y = bar_y(b);
    let cy = y + BAR_H / 2.0;
    let mut push = |r: R, h: Hit| b.hits.push((r, h));
    if !compact {
        let labels: Vec<(String, bool)> = b.tabs.iter().map(|t| (t.label(), t.incognito)).collect();
        let r = (chrome::INSET, 2.0, b.w - chrome::INSET - 8.0, STRIP_H - 4.0);
        b.strip.layout(&b.text, r, labels.iter().map(|(l, d)| (l.as_str(), *d)), b.active, true);
        for (r, h) in b.strip.parts() {
            b.hits.push((
                r,
                match h {
                    StripHit::Tab(i) => Hit::Tab(i),
                    StripHit::Close(i) => Hit::TabClose(i),
                    StripHit::Add => Hit::TabAdd,
                },
            ));
        }
        let mut push = |r: R, h: Hit| b.hits.push((r, h));
        let mut x = 8.0;
        for h in [Hit::Back, Hit::Forward, Hit::Reload] {
            push((x, cy - BTN / 2.0, BTN, BTN), h);
            x += BTN + 4.0;
        }
    } else {
        push((chrome::INSET, cy - BTN / 2.0, BTN, BTN), Hit::Back);
    }
    let ar = address_rect(b);
    let text_r = address_text_rect(b);
    let mut push = |r: R, h: Hit| b.hits.push((r, h));
    let mut ix = ar.0 + ar.2 - 28.0;
    if !compact {
        push((ix, ar.1 + 2.0, 26.0, ar.3 - 4.0), Hit::Star);
        ix -= 28.0;
    }
    push((ix, ar.1 + 2.0, 26.0, ar.3 - 4.0), Hit::Shield);
    push(text_r, Hit::Address);
    let right = b.w - 8.0;
    let second = if compact { Hit::TabCount } else { Hit::Downloads };
    push((right - 2.0 * BTN - 4.0, cy - BTN / 2.0, BTN, BTN), second);
    push((right - BTN, cy - BTN / 2.0, BTN, BTN), Hit::Menu);
    let ccy = controls_cy(b);
    let mut push = |r: R, h: Hit| b.hits.push((r, h));
    for c in Control::ALL {
        push(chrome::rect(c, ccy), Hit::Ctl(c));
    }
    let tr = address_text_rect(b);
    b.address.set_rect(tr, &b.text);
    let h = chrome_height(b);
    if let Some(f) = b.find.as_mut() {
        let fy = h;
        let fr = (8.0, fy + 4.0, (b.w * 0.4).clamp(160.0, 360.0), FIELD_H);
        f.field.set_rect(fr, &b.text);
        b.hits.push((fr, Hit::FindField));
        let mut x = fr.0 + fr.2 + 8.0 + 90.0;
        for hh in [Hit::FindPrev, Hit::FindNext] {
            b.hits.push(((x, fy + (FIND_H - BTN) / 2.0, BTN, BTN), hh));
            x += BTN + 4.0;
        }
        b.hits.push(((b.w - 8.0 - BTN, fy + (FIND_H - BTN) / 2.0, BTN, BTN), Hit::FindClose));
    }
    if b.page_fullscreen {
        return 0.0;
    }
    h
}

fn col(k: &str) -> lite_ui::tiny_skia::Color {
    theme::current().color(k)
}

/// An icon button: highlight on hover, the glyph faded when disabled.
pub fn icon_button(cv: &mut Canvas, r: R, name: &str, hover: f32, enabled: bool, active: bool) {
    if enabled {
        widgets::highlight(cv, r, (r.3 / 2.0).min(10.0), 0.10, hover);
    }
    let ink = if active {
        col("palette.accent")
    } else if enabled {
        col("palette.text")
    } else {
        fade(col("palette.muted"), 0.45)
    };
    icon::draw(cv, name, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 18.0, ink);
}

pub fn paint(b: &mut Browser, cv: &mut Canvas) {
    let w = b.w;
    let th = theme::current();
    let total = chrome_height(b) + if b.find.is_some() { FIND_H } else { 0.0 };
    cv.fill(th.color("palette.panel"));
    let incognito = b.tab().is_some_and(|t| t.incognito);
    if incognito {
        // A private tab tints the toolbar, as LiteAura's does.
        fill_rect(cv, 0.0, bar_y(b), w, BAR_H, fade(col("palette.accent"), 0.10));
    }
    let hit_r = |h: Hit| b.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r);
    let fx = |h: Hit| b.fx.get(h);
    // Window controls.
    let hover_ctl = match b.fx.current() {
        Some(Hit::Ctl(c)) => Some(c),
        _ => None,
    };
    chrome::paint(cv, controls_cy(b), ffi::is_fullscreen(), hover_ctl);
    let tab = b.tab();
    let (back, fwd, loading, progress) = tab.map(|t| (t.back, t.forward, t.loading, t.progress)).unwrap_or_default();
    if !b.compact() {
        let fxs = &b.fx;
        b.strip.paint(cv, &mut b.text, b.active, |h| match h {
            StripHit::Tab(i) => fxs.get(Hit::Tab(i)),
            StripHit::Close(i) => fxs.get(Hit::TabClose(i)),
            StripHit::Add => fxs.get(Hit::TabAdd),
        });
        if let Some(r) = hit_r(Hit::Back) {
            icon_button(cv, r, "ui/arrow-left", fx(Hit::Back), back, false);
        }
        if let Some(r) = hit_r(Hit::Forward) {
            icon_button(cv, r, "ui/forward", fx(Hit::Forward), fwd, false);
        }
        if let Some(r) = hit_r(Hit::Reload) {
            icon_button(cv, r, if loading { "ui/close" } else { "ui/refresh" }, fx(Hit::Reload), true, false);
        }
        if let Some(r) = hit_r(Hit::Downloads) {
            let running: Vec<_> = b.downloads.iter().filter(|d| d.active()).collect();
            icon_button(cv, r, "ui/download", fx(Hit::Downloads), true, !running.is_empty());
            if !running.is_empty() {
                let (got, all): (f64, f64) = running.iter().fold((0.0, 0.0), |(g, t), d| (g + d.received(), t + d.total()));
                let frac = if all > 0.0 { (got / all) as f32 } else { 0.0 };
                feedback::progress(cv, (r.0 + 6.0, r.1 + r.3 - 4.0, r.2 - 12.0, 2.0), frac, false);
            }
        }
    } else {
        if let Some(r) = hit_r(Hit::Back) {
            icon_button(cv, r, "ui/arrow-left", fx(Hit::Back), back, false);
        }
        if let Some(r) = hit_r(Hit::TabCount) {
            widgets::highlight(cv, r, 10.0, 0.10, fx(Hit::TabCount));
            let n = b.tabs.len().to_string();
            let inner = (r.0 + 7.0, r.1 + 7.0, r.2 - 14.0, r.3 - 14.0);
            fill_rrect(cv, inner.0, inner.1, inner.2, inner.3, 4.0, col("style.edge"));
            fill_rrect(cv, inner.0 + 1.5, inner.1 + 1.5, inner.2 - 3.0, inner.3 - 3.0, 3.0, col("palette.panel"));
            b.text.draw_center(cv, &n, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0 + 4.0, 11.0, Weight::Medium, col("palette.text"));
        }
    }
    if let Some(r) = hit_r(Hit::Menu) {
        icon_button(cv, r, "ui/more", fx(Hit::Menu), true, matches!(b.popup, Some(Popup::Menu { .. })));
    }
    // The address bar.
    let ar = address_rect(b);
    let placeholder = i18n::t("plugin.browser.toolbar.address");
    {
        // The frame covers the whole field; the text area stops before the icons.
        let radius = th.num("style.control_radius").min(ar.3 / 2.0);
        let focused = b.address.focused;
        fill_rrect(cv, ar.0, ar.1, ar.2, ar.3, radius, col(if focused { "control.field_focus" } else { "control.field_border" }));
        fill_rrect(cv, ar.0 + 1.0, ar.1 + 1.0, ar.2 - 2.0, ar.3 - 2.0, (radius - 1.0).max(0.0), col("control.field"));
        b.address.style.framed = false;
        b.address.paint(cv, &mut b.text, placeholder);
    }
    if let Some(r) = hit_r(Hit::Shield) {
        let on = b.settings.adblock;
        icon_button(cv, r, "ui/shield", fx(Hit::Shield), true, on);
    }
    if let Some(r) = hit_r(Hit::Star) {
        let marked = b.is_bookmarked();
        let home = b.tab().is_none_or(|t| t.is_home());
        icon_button(cv, r, "ui/star", fx(Hit::Star), !home, marked);
    }
    // The find bar.
    let base = chrome_height(b);
    if let Some(f) = b.find.as_ref() {
        fill_rect(cv, 0.0, base, w, 1.0, col("style.edge"));
        f.field.paint(cv, &mut b.text, i18n::t("plugin.browser.find.placeholder"));
        let fr = f.field.rect();
        let label = if f.field.is_empty() {
            String::new()
        } else if f.count == 0 {
            i18n::t("plugin.browser.find.none").to_string()
        } else {
            i18n::tf("plugin.browser.find.count", &[("index", &f.index.max(1).to_string()), ("count", &f.count.to_string())])
        };
        b.text.draw_fit(cv, &label, fr.0 + fr.2 + 10.0, base + FIND_H / 2.0 + 4.5, 12.0, Weight::Mono, col("palette.muted"), 84.0);
        for (h, name) in [(Hit::FindPrev, "ui/chevron-up"), (Hit::FindNext, "ui/chevron-down"), (Hit::FindClose, "ui/close")] {
            if let Some(r) = hit_r(h) {
                icon_button(cv, r, name, fx(h), true, false);
            }
        }
    }
    // The hairline under the chrome and the load progress over it.
    fill_rect(cv, 0.0, total - 1.0, w, 1.0, col("style.edge"));
    if loading {
        let p = progress.max(0.05);
        fill_rect(cv, 0.0, total - 3.0, (w * p).round(), 2.0, col("palette.accent"));
    }
    // A toast over the chrome when the page is a web page (the start page shows its own).
    if b.tab().is_some_and(|t| !t.is_home()) && b.toast.shown() {
        let r = b.toast.place(&b.text, w, total + 40.0);
        let r = (r.0, bar_y(b) + (BAR_H - 34.0) / 2.0, r.2, 34.0);
        b.toast.rect = Some(r);
        b.toast.paint(cv, &mut b.text);
    }
}

fn hit_at(b: &Browser, x: f32, y: f32) -> Hit {
    b.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h).unwrap_or(Hit::Drag)
}

pub fn pointer(b: &mut Browser, kind: i32, x: f32, y: f32, button: u32) {
    match kind {
        ffi::ENTER | ffi::MOTION => {
            if b.addr_drag {
                if b.address.drag(x, y, &b.text) {
                    b.mark_chrome();
                }
                return;
            }
            let h = hit_at(b, x, y);
            let shown = if h == Hit::Drag || h == Hit::Address || h == Hit::FindField { None } else { Some(h) };
            for k in b.fx.hover(shown) {
                mark(b, k);
            }
            ffi::cursor(ffi::CHROME, if h == Hit::Address || h == Hit::FindField { ffi::C_TEXT } else { ffi::C_ARROW });
        }
        ffi::LEAVE => {
            for k in b.fx.hover(None) {
                mark(b, k);
            }
        }
        ffi::PRESS => {
            let h = hit_at(b, x, y);
            b.press = Some(h);
            match h {
                Hit::Address => {
                    if !b.address.focused {
                        b.address.focused = true;
                        b.close_find_focus();
                        b.address.select_all(&b.text);
                    } else {
                        b.address.press(x, y, false, &b.text);
                        b.addr_drag = true;
                    }
                    b.address.damage_all();
                    b.mark_chrome();
                }
                Hit::FindField => {
                    if let Some(f) = b.find.as_mut() {
                        f.field.focused = true;
                        f.field.press(x, y, false, &b.text);
                    }
                    b.blur_address();
                    b.mark_chrome();
                }
                Hit::Drag => {
                    if button == 0x110 {
                        ffi::window(ffi::W_MOVE);
                    }
                }
                Hit::Tab(i) if button == 0x112 => b.close_tab(i),
                Hit::Tab(i) if button == 0x110 => b.activate(i),
                _ => {}
            }
        }
        ffi::RELEASE => {
            b.addr_drag = false;
            b.address.release();
            let h = hit_at(b, x, y);
            if b.press.take() != Some(h) || button != 0x110 {
                return;
            }
            press(b, h);
        }
        _ => {}
    }
}

fn mark(b: &mut Browser, k: Hit) {
    if let Some((r, _)) = b.hits.iter().find(|(_, h)| *h == k) {
        ffi::update(ffi::CHROME, lite_ui::geom::inflate(*r, 2.0));
    }
}

/// A click (press and release on the same part).
pub fn press(b: &mut Browser, h: Hit) {
    match h {
        Hit::Ctl(Control::Close) => {
            b.save_session();
            ffi::window(ffi::W_CLOSE);
        }
        Hit::Ctl(Control::Fullscreen) => ffi::window(ffi::W_FULLSCREEN),
        Hit::TabClose(i) => b.close_tab(i),
        Hit::TabAdd => b.new_tab(false),
        Hit::Back => b.act(a::BACK),
        Hit::Forward => b.act(a::FORWARD),
        Hit::Reload => b.reload(),
        Hit::Shield => {
            let on = !b.settings.adblock;
            b.set_adblock(on);
            let (_, blocked, _) = lite_browser_core::filter::stats();
            let msg = if on {
                i18n::tp("plugin.browser.shield.onBlocked", blocked as i64, &[("count", &blocked.to_string())])
            } else {
                i18n::t("plugin.browser.shield.off").to_string()
            };
            b.toast.show(msg, false);
            b.mark_chrome();
        }
        Hit::Star => b.toggle_bookmark(),
        Hit::Downloads => toggle_panel(b, PanelKind::Downloads),
        Hit::TabCount => toggle_panel(b, PanelKind::Tabs),
        Hit::Menu => {
            if matches!(b.popup, Some(Popup::Menu { .. })) {
                b.close_popup();
            } else {
                let anchor = b.hits.iter().find(|(_, x)| *x == Hit::Menu).map(|(r, _)| *r).unwrap_or_default();
                popups::open_main_menu(b, anchor);
            }
        }
        Hit::FindPrev => b.find_step(true),
        Hit::FindNext => b.find_step(false),
        Hit::FindClose => b.close_find(),
        _ => {}
    }
}

fn toggle_panel(b: &mut Browser, kind: PanelKind) {
    if matches!(b.popup, Some(Popup::Panel(ref p)) if p.kind == kind) {
        b.close_popup();
    } else {
        b.open_panel(kind);
    }
}

/// A key on the chrome surface; false when it is not the chrome's.
pub fn key(b: &mut Browser, key: Key) -> bool {
    if b.find.as_ref().is_some_and(|f| f.field.focused) {
        if (key.ctrl || key.alt) && b.page_key(key) {
            return true;
        }
        b.find_key(key);
        return true;
    }
    if b.address.focused {
        // Ctrl+L, Ctrl+T, ... still work; Ctrl+A/C/V/X/Z belong to the field.
        if key.ctrl && !matches!(key.letter, Some('a' | 'c' | 'v' | 'x' | 'z' | 'y' | 'u')) && key.code != lite_ui::keys::code::LEFT && key.code != lite_ui::keys::code::RIGHT && b.page_key(key) {
            return true;
        }
        b.address_key(key);
        return true;
    }
    false
}

impl Browser {
    /// The find field gives the keyboard back (the address bar took it).
    pub fn close_find_focus(&mut self) {
        if let Some(f) = self.find.as_mut() {
            f.field.focused = false;
        }
    }
}
