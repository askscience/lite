//! The chrome, two rows on the page's tone: the window controls and the open pages; back,
//! forward, reload, the address field and the browser's buttons (ad blocking, downloads,
//! More, settings). Under them the find bar while it is open, and the load progress line.
//!
//! In a narrow window ([`chrome::NARROW`]) only the chosen page is named, and downloads,
//! the star's twin, the list of pages and everything of More are in the menu of the gear.

use lite_ui::access::{self, Info, Role};
use lite_ui::button::IconButton;
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::chrome::{self, Control};
use lite_ui::geom::inside;
use lite_ui::tabs::{Mark, StripHit};
use lite_ui::text::baseline;
use lite_ui::{feedback, field, i18n, icon, theme, Canvas, Key, Weight, R};

use crate::ffi::{self, a};
use crate::popups::{self, PanelKind, Popup};
use crate::state::{Browser, ADDRESS_SIZE};

/// The two rows.
pub const CHROME_H: f32 = 100.0;
pub const FIND_H: f32 = 45.0;
/// Where the rows' buttons are centered.
const ROW1: f32 = lite_ui::top::CY;
const ROW2: f32 = 72.0;
const BTN: f32 = 34.0;
const STEP: f32 = BTN + 4.0;
/// The first button's center from the side.
const SIDE: f32 = 31.0;
const FIELD_H: f32 = 36.0;
/// From the field's end to the text, past its icon.
const FIELD_TEXT: f32 = 40.0;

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
    /// More: what is done with pages.
    Menu,
    /// The browser's choices.
    Settings,
    FindField,
    FindPrev,
    FindNext,
    FindClose,
    /// An empty part of the chrome: drags the window.
    Drag,
    // The start page.
    Ask,
    Bookmark(usize),
    AddBookmark,
    Recent(usize),
    News(usize),
    NewsRefresh,
    // Popups.
    Row(usize),
    RowButton(usize, u8),
    HeadButton,
    /// The field of a panel that asks for something, and its button.
    PanelField,
    PanelSubmit,
}

/// Whether (`x`, `y`) is on a window control.
pub fn on_controls(b: &Browser, x: f32, y: f32) -> bool {
    chrome::hit(b.w, ROW1, x, y).is_some()
}

fn square(cx: f32, cy: f32) -> R {
    (cx - BTN / 2.0, cy - BTN / 2.0, BTN, BTN)
}

/// The buttons after the address field, from the left.
fn after(b: &Browser) -> &'static [Hit] {
    if b.compact() {
        &[Hit::Shield, Hit::Settings]
    } else {
        &[Hit::Shield, Hit::Downloads, Hit::Menu, Hit::Settings]
    }
}

/// The address field (window coordinates).
pub fn address_rect(b: &Browser) -> R {
    let x = SIDE + 2.0 * STEP + BTN / 2.0 + 12.0;
    let end = b.w - SIDE - (after(b).len() - 1) as f32 * STEP - BTN / 2.0 - 12.0;
    (x, ROW2 - FIELD_H / 2.0, (end - x).max(60.0), FIELD_H)
}

/// The names of the open pages.
fn names(b: &Browser) -> Vec<String> {
    b.tabs.iter().map(|t| t.label()).collect()
}

/// Lays the chrome out; returns its height.
pub fn layout(b: &mut Browser) -> f32 {
    b.hits.clear();
    let narrow = b.compact();
    let names = names(b);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    // 8 px after the controls, 2 in a narrow window.
    let x = SIDE + STEP + BTN / 2.0 + if narrow { 6.0 } else { 12.0 };
    b.strip.layout(&b.text, x, b.w - 14.0, ROW1, &names, b.active, narrow);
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
    let ar = address_rect(b);
    let end = after(b);
    let first = b.w - SIDE - (end.len() - 1) as f32 * STEP;
    let mut push = |r: R, h: Hit| b.hits.push((r, h));
    for (i, h) in [Hit::Back, Hit::Forward, Hit::Reload].into_iter().enumerate() {
        push(square(SIDE + i as f32 * STEP, ROW2), h);
    }
    for (i, h) in end.iter().enumerate() {
        push(square(first + i as f32 * STEP, ROW2), *h);
    }
    push(ar, Hit::Address);
    let star = b.tab().is_some_and(|t| !t.is_home());
    if star {
        b.hits.push(((ar.0 + ar.2 - 23.0 - 14.0, ar.1 + 4.0, 28.0, ar.3 - 8.0), Hit::Star));
    }
    for c in Control::ALL {
        b.hits.push((chrome::rect(c, b.w, ROW1), Hit::Ctl(c)));
    }
    let tail = if star { 40.0 } else { 16.0 };
    b.address.set_rect((ar.0 + FIELD_TEXT, ar.1, (ar.2 - FIELD_TEXT - tail).max(20.0), ar.3), &b.text);
    if let Some(f) = b.find.as_mut() {
        let cy = CHROME_H + FIELD_H / 2.0;
        // The field, then its count and the arrows; the cross under the gear.
        let fr = (14.0, CHROME_H, (b.w - 28.0 - 3.0 * STEP - 96.0).clamp(120.0, 420.0), FIELD_H);
        f.field.set_rect((fr.0 + FIELD_TEXT, fr.1, fr.2 - FIELD_TEXT - 16.0, fr.3), &b.text);
        b.hits.push((fr, Hit::FindField));
        let mut x = fr.0 + fr.2 + 96.0 + BTN / 2.0;
        for h in [Hit::FindPrev, Hit::FindNext] {
            b.hits.push((square(x, cy), h));
            x += STEP;
        }
        b.hits.push((square(b.w - SIDE, cy), Hit::FindClose));
    }
    if b.page_fullscreen {
        return 0.0;
    }
    CHROME_H
}

fn col(k: &str) -> lite_ui::tiny_skia::Color {
    theme::current().color(k)
}

/// An address as it is read: the site, then the rest of it.
fn address_parts(url: &str) -> (String, String) {
    match url::Url::parse(url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => {
            let host = u.host_str().unwrap_or("");
            let host = host.strip_prefix("www.").unwrap_or(host);
            let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
            let mut rest = u.path().trim_end_matches('/').to_string();
            if let Some(q) = u.query() {
                rest.push('?');
                rest.push_str(q);
            }
            (format!("{host}{port}"), rest)
        }
        _ => (String::new(), url.to_string()),
    }
}

/// The ground of a field, and the ring of the one with the keyboard.
fn field_ground(cv: &mut Canvas, r: R, focused: bool) {
    let radius = theme::current().pill(r.3);
    if focused {
        field::frame(cv, r, radius, true);
    } else {
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, col("palette.soft"));
    }
}

fn paint_address(b: &mut Browser, cv: &mut Canvas) {
    let ar = address_rect(b);
    let focused = b.address.focused;
    let placeholder = i18n::t("plugin.browser.toolbar.address");
    field_ground(cv, ar, focused);
    let (fg, muted) = (col("palette.text"), col("palette.muted"));
    let url = b.tab().filter(|t| !t.is_home()).map(|t| t.url.clone()).unwrap_or_default();
    let mark = if focused || url.is_empty() {
        "ui/search"
    } else if url.starts_with("https:") {
        "ui/lock"
    } else {
        "ui/globe"
    };
    icon::draw(cv, mark, ar.0 + 23.5, ar.1 + ar.3 / 2.0, 16.0, if focused { fg } else { muted });
    if focused {
        b.address.paint(cv, &mut b.text, placeholder);
        return;
    }
    access::add(cv, ar, || Info::new(Role::Field, placeholder));
    let tr = b.address.rect();
    let y = baseline(ar.1, ar.3, ADDRESS_SIZE);
    if url.is_empty() {
        b.text.draw_fit(cv, placeholder, tr.0, y, ADDRESS_SIZE, Weight::Regular, muted, tr.2);
        return;
    }
    let (host, rest) = address_parts(&url);
    let end = b.text.draw_fit(cv, &host, tr.0, y, ADDRESS_SIZE, Weight::Medium, fg, tr.2);
    let room = tr.0 + tr.2 - end;
    if room > 12.0 && !rest.is_empty() {
        b.text.draw_fit(cv, &rest, end, y, ADDRESS_SIZE, Weight::Regular, muted, room);
    }
}

pub fn paint(b: &mut Browser, cv: &mut Canvas) {
    let w = b.w;
    let total = CHROME_H + if b.find.is_some() { FIND_H } else { 0.0 };
    lite_ui::hosted::fill_body(cv, col("palette.tone"));
    let hover_ctl = match b.fx.current() {
        Some(Hit::Ctl(c)) => Some(c),
        _ => None,
    };
    chrome::paint(cv, b.w, ROW1, ffi::is_fullscreen(), hover_ctl);
    {
        let names = names(b);
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let (tabs, fxs) = (&b.tabs, &b.fx);
        let mark = |i: usize| match &tabs[i] {
            t if t.incognito => Mark::Icon("ui/incognito"),
            t if t.is_home() => Mark::Icon("ui/home"),
            t => t.icon.as_ref().map_or(Mark::Letter, Mark::Picture),
        };
        b.strip.paint(cv, &mut b.text, &names, mark, |h| match h {
            StripHit::Tab(i) => fxs.get(Hit::Tab(i)),
            StripHit::Close(i) => fxs.get(Hit::TabClose(i)),
            StripHit::Add => fxs.get(Hit::TabAdd),
        });
    }
    let (back, fwd, loading, progress) = b.tab().map(|t| (t.back, t.forward, t.loading, t.progress)).unwrap_or_default();
    let running: Vec<_> = b.downloads.iter().filter(|d| d.active()).collect();
    for (r, h) in &b.hits {
        let button = match h {
            Hit::Back => IconButton::new("ui/chevron-left").disabled(!back),
            Hit::Forward => IconButton::new("ui/chevron-right").disabled(!fwd),
            Hit::Reload => IconButton::new(if loading { "ui/close" } else { "ui/refresh" }),
            // Faint while nothing is blocked.
            Hit::Shield if b.settings.adblock => IconButton::new("ui/shield"),
            Hit::Shield => IconButton::new("ui/shield").color(col("palette.faint")),
            Hit::Downloads => IconButton::new("ui/download").active(!running.is_empty()),
            Hit::Menu => IconButton::new("ui/more"),
            Hit::Settings => IconButton::new("ui/settings").active(b.compact() && !running.is_empty()),
            Hit::FindPrev => IconButton::new("ui/chevron-up"),
            Hit::FindNext => IconButton::new("ui/chevron-down"),
            Hit::FindClose => IconButton::new("ui/close"),
            _ => continue,
        };
        button.paint(cv, *r, b.fx.get(*h));
        if *h == Hit::Downloads && !running.is_empty() {
            let (got, all): (f64, f64) = running.iter().fold((0.0, 0.0), |(g, t), d| (g + d.received(), t + d.total()));
            let frac = if all > 0.0 { (got / all) as f32 } else { 0.0 };
            feedback::progress(cv, (r.0 + 7.0, r.1 + r.3 - 3.0, r.2 - 14.0, 2.0), frac, false);
        }
    }
    paint_address(b, cv);
    if let Some((r, _)) = b.hits.iter().find(|(_, h)| *h == Hit::Star) {
        let star = IconButton::new("ui/star").size(16.0).active(b.is_bookmarked());
        let star = if b.is_bookmarked() { star } else { star.color(col("palette.muted")) };
        star.paint(cv, *r, b.fx.get(Hit::Star));
    }
    if let Some(f) = b.find.as_ref() {
        let fr = b.hits.iter().find(|(_, h)| *h == Hit::FindField).map(|(r, _)| *r).unwrap_or_default();
        field_ground(cv, fr, f.field.focused);
        icon::draw(cv, "ui/search", fr.0 + 23.5, fr.1 + fr.3 / 2.0, 16.0, col(if f.field.focused { "palette.text" } else { "palette.muted" }));
        f.field.paint(cv, &mut b.text, i18n::t("plugin.browser.find.placeholder"));
        let label = if f.field.is_empty() {
            String::new()
        } else if f.count == 0 {
            i18n::t("plugin.browser.find.none").to_string()
        } else {
            i18n::tf("plugin.browser.find.count", &[("index", &f.index.max(1).to_string()), ("count", &f.count.to_string())])
        };
        b.text.draw_fit(cv, &label, fr.0 + fr.2 + 12.0, baseline(fr.1, fr.3, 12.5), 12.5, Weight::Regular, col("palette.muted"), 80.0);
    }
    // The load progress, along the lower edge.
    if loading {
        fill_rect(cv, 0.0, total - 2.0, (w * progress.max(0.05)).round(), 2.0, col("palette.accent"));
    }
    // A toast over the chrome when a site is shown (the start page shows its own).
    if b.tab().is_some_and(|t| !t.is_home()) && b.toast.shown() {
        let r = b.toast.place(&b.text, w, total + 40.0);
        b.toast.rect = Some((r.0, ROW2 - r.3 / 2.0, r.2, r.3));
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
        Hit::Menu | Hit::Settings => {
            if matches!(b.popup, Some(Popup::Menu { .. })) {
                b.close_popup();
            } else {
                let anchor = b.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r).unwrap_or_default();
                popups::open_menu(b, h, anchor);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_shows_its_site_first() {
        let parts = |u| address_parts(u);
        assert_eq!(parts("https://www.example.org/a/b?q=1"), ("example.org".into(), "/a/b?q=1".into()));
        assert_eq!(parts("http://localhost:8080/"), ("localhost:8080".into(), String::new()));
        assert_eq!(parts("file:///tmp/x.html"), (String::new(), "file:///tmp/x.html".into()));
    }
}
