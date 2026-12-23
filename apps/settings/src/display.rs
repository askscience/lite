//! Display's screens: for each its scale, resolution and refresh rate, on or off,
//! and where they stand when there are several (`lite_ui::screenmap`).
//!
//! A change shows at once and asks "Keep these settings?": without an answer in
//! [`TRIAL`] the screens go back to how they were, so that a mode the screen cannot
//! show needs no key press to get out of. Only what is kept is saved
//! ([`lite_core::displays`]).

use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

use lite_core::displays::{self, Screen, Setting};
use lite_core::sway::{self, Ipc};
use lite_core::theme::fg;
use lite_ui::dialog::Confirm;
use lite_ui::field::CONTROL_H;
use lite_ui::layout::{Pos, GROUP_GAP, PAD_X};
use lite_ui::menu::Select;
use lite_ui::screenmap::{self, Desk, ScreenMap};
use lite_ui::widgets::{self, SWITCH_H, SWITCH_W};
use lite_ui::{feedback, i18n, layout, Canvas, Text, Weight, R};

use crate::{Hit, View};

/// How long a change waits for "Keep".
const TRIAL: Duration = Duration::from_secs(15);
const MAP_H: f32 = 150.0;

/// A control of the page; the number is the screen's place in [`Page::screens`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ScreenHit {
    Map,
    On(usize),
    Scale(usize),
    Size(usize),
    Rate(usize),
}

/// A change waiting for an answer.
struct Trial {
    before: Vec<Setting>,
    /// The floating windows and their places, which a smaller screen moves.
    windows: Vec<(i64, (i32, i32, i32, i32))>,
    until: Instant,
    left: u64,
    dialog: Confirm,
}

#[derive(Default)]
pub struct Page {
    pub screens: Vec<Screen>,
    pub map: ScreenMap,
    trial: Option<Trial>,
    pub toast: feedback::Toast,
    /// sway's output events, while the page is on screen.
    ipc: Option<Ipc>,
}

fn percent(s: f32) -> String {
    format!("{}%", (s * 100.0).round() as i32)
}

fn hertz(mhz: u32) -> String {
    let hz = mhz as f32 / 1000.0;
    if (hz - hz.round()).abs() < 0.02 {
        format!("{} Hz", hz.round() as i32)
    } else {
        format!("{hz:.2} Hz")
    }
}

impl Page {
    pub fn show(&mut self) {
        self.screens = displays::screens_now();
        if self.ipc.is_none() {
            self.ipc = Ipc::connect_to(r#"["output"]"#);
        }
    }

    /// The page left the screen: a change nobody kept goes back.
    pub fn hidden(&mut self) {
        self.revert();
        self.ipc = None;
        self.map = ScreenMap::default();
    }

    pub fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.ipc.iter().map(|i| i.events.as_fd()).collect()
    }

    /// sway changed an output (or another program did).
    pub fn fd_ready(&mut self) -> bool {
        let mut any = false;
        if !self.ipc.as_mut().is_some_and(|i| i.drain_each(|_, _| any = true)) {
            self.ipc = None;
        }
        if !any {
            return false;
        }
        let now = displays::screens_now();
        let changed = now != self.screens;
        self.screens = now;
        changed
    }

    fn settings(&self) -> Vec<Setting> {
        self.screens.iter().map(|s| s.setting(&self.screens)).collect()
    }

    /// The screens that are on and their place on the desk.
    fn desks(&self) -> (Vec<usize>, Vec<Desk>) {
        (0..self.screens.len()).filter(|&i| self.screens[i].on).map(|i| (i, self.screens[i].rect)).unzip()
    }

    /// The choices of a control: labels, and the one in use.
    pub fn choices(&self, h: ScreenHit) -> (Vec<String>, Option<usize>) {
        let Some((s, m)) = self.screen_of(h) else { return (Vec::new(), None) };
        match h {
            ScreenHit::Scale(_) => {
                let v = s.scales(m);
                let label = |k: f32| {
                    let (w, h) = s.room(m, k);
                    format!("{} · {w} × {h}", percent(k))
                };
                (v.iter().map(|&k| label(k)).collect(), v.iter().position(|k| (k - s.scale).abs() < 0.01))
            }
            ScreenHit::Size(_) => {
                let v = s.sizes();
                (v.iter().map(|z| format!("{} × {}", z.0, z.1)).collect(), v.iter().position(|z| *z == (m.width, m.height)))
            }
            ScreenHit::Rate(_) => {
                let v = s.rates((m.width, m.height));
                (v.iter().map(|r| hertz(r.refresh)).collect(), v.iter().position(|r| *r == m))
            }
            _ => (Vec::new(), None),
        }
    }

    fn screen_of(&self, h: ScreenHit) -> Option<(&Screen, displays::Mode)> {
        let (ScreenHit::Scale(i) | ScreenHit::Size(i) | ScreenHit::Rate(i)) = h else { return None };
        let s = self.screens.get(i)?;
        Some((s, s.mode?))
    }

    /// Row `n` of a control's menu was chosen.
    pub fn choose(&mut self, h: ScreenHit, n: usize) {
        let Some((s, m)) = self.screen_of(h) else { return };
        let (mut scale, mut mode) = (s.scale, m);
        match h {
            ScreenHit::Scale(_) => scale = s.scales(m)[n],
            ScreenHit::Size(_) => {
                let Some(new) = s.sizes().get(n).and_then(|z| s.mode_of(*z)) else { return };
                mode = new;
                // The scale of a large mode may leave a small one no room.
                let fits = Screen { scale: 1.0, ..s.clone() }.scales(mode);
                scale = fits.into_iter().filter(|k| *k <= scale + 0.01).fold(1.0, f32::max);
            }
            ScreenHit::Rate(_) => mode = s.rates((m.width, m.height))[n],
            _ => return,
        }
        let room = s.room(mode, scale);
        let i = match h {
            ScreenHit::Scale(i) | ScreenHit::Size(i) | ScreenHit::Rate(i) => i,
            _ => return,
        };
        let mut set = self.settings();
        (set[i].scale, set[i].mode) = (scale, Some(mode));
        let (on, desks) = self.desks();
        if let Some(k) = on.iter().position(|o| *o == i) {
            place(&mut set, &on, &screenmap::resized(&desks, k, room));
        }
        self.change(set);
    }

    /// The screens were dragged into other places.
    pub fn arranged(&mut self, desks: &[Desk]) {
        let mut set = self.settings();
        let (on, _) = self.desks();
        place(&mut set, &on, desks);
        self.change(set);
    }

    /// Whether screen `i` may be turned off: another one must be on.
    pub fn may_toggle(&self, i: usize) -> bool {
        self.screens.iter().enumerate().any(|(k, s)| k != i && s.on)
    }

    pub fn toggle(&mut self, i: usize) {
        if i >= self.screens.len() || !self.may_toggle(i) {
            return;
        }
        let mut set = self.settings();
        let (mut on, mut desks) = self.desks();
        if self.screens[i].on {
            set[i].on = false;
            if let Some(k) = on.iter().position(|o| *o == i) {
                on.remove(k);
                desks.remove(k);
            }
            place(&mut set, &on, &screenmap::tidy(&desks, None));
        } else {
            // As it was the last time it was used, else as sway finds best.
            let known = displays::load().into_iter().find(|s| s.id == set[i].id);
            set[i] = match known {
                Some(k) => Setting { on: true, ..k },
                None => Setting { on: true, mode: self.screens[i].modes.first().copied(), at: None, scale: 1.0, id: set[i].id.clone() },
            };
            if let (Some((x, y)), Some(m)) = (set[i].at, set[i].mode) {
                let (w, h) = self.screens[i].room(m, set[i].scale);
                on.push(i);
                desks.push((x, y, w, h));
                place(&mut set, &on, &screenmap::tidy(&desks, None));
            }
        }
        self.change(set);
    }

    /// Applies `set` on trial.
    fn change(&mut self, set: Vec<Setting>) {
        let now = self.settings();
        if set == now {
            return;
        }
        let (before, windows) = match self.trial.take() {
            Some(t) => (t.before, t.windows),
            None => (now, sway::floating_places()),
        };
        let taken = displays::apply(&set);
        self.screens = displays::screens_now();
        let lit = set.iter().filter(|s| s.on).count();
        if !taken || self.screens.iter().filter(|s| s.on).count() < lit {
            self.back(&before, &windows);
            self.toast.show(i18n::t("lite.settings.screens.refused").to_string(), true);
            return;
        }
        sway::fit_floating();
        let mut t = Trial { before, windows, until: Instant::now() + TRIAL, left: 0, dialog: Confirm::new(String::new(), "", "", false) };
        t.count();
        self.trial = Some(t);
    }

    fn back(&mut self, before: &[Setting], windows: &[(i64, (i32, i32, i32, i32))]) {
        displays::apply(before);
        sway::place_floating(windows);
        self.screens = displays::screens_now();
    }

    /// Back to how the screens were before the change.
    pub fn revert(&mut self) {
        if let Some(t) = self.trial.take() {
            self.back(&t.before, &t.windows);
        }
    }

    pub fn keep(&mut self) {
        if self.trial.take().is_none() {
            return;
        }
        self.screens = displays::screens_now();
        if let Err(e) = displays::save(&self.settings()) {
            eprintln!("lite-settings: {}: {e}", displays::path().display());
        }
    }

    pub fn asking(&self) -> bool {
        self.trial.is_some()
    }

    /// The countdown: true when the dialog must be painted again.
    pub fn tick(&mut self, now: Instant) -> bool {
        let Some(t) = &mut self.trial else { return false };
        if now >= t.until {
            self.revert();
            return true;
        }
        t.count()
    }

    /// When the countdown moves next.
    pub fn deadline(&self) -> Option<Instant> {
        self.trial.as_ref().map(|t| t.until - Duration::from_secs(t.left.saturating_sub(1)))
    }

    pub fn dialog_buttons(&self) -> Option<[R; 2]> {
        self.trial.as_ref().map(|t| [t.dialog.cancel_r, t.dialog.ok_r])
    }

    pub fn paint_dialog(&mut self, cv: &mut Canvas, text: &mut Text, w: f32, h: f32, hover: [f32; 2]) {
        if let Some(t) = &mut self.trial {
            t.dialog.layout(text, w, h);
            t.dialog.paint(cv, text, (0.0, 0.0, w, h), hover);
        }
    }
}

impl Trial {
    /// Writes the seconds left into the question; true when they changed.
    fn count(&mut self) -> bool {
        let left = self.until.saturating_duration_since(Instant::now()).as_millis().div_ceil(1000) as u64;
        if left == self.left {
            return false;
        }
        self.left = left;
        let back = i18n::tf("lite.settings.screens.back", &[("seconds", &left.to_string())]);
        let ask = format!("{}\n{back}", i18n::t("lite.settings.screens.keep"));
        self.dialog = Confirm::new(ask, i18n::t("lite.settings.screens.keep.ok"), i18n::t("lite.settings.screens.keep.cancel"), false);
        true
    }
}

/// Writes the places `desks` of the screens `on` into their settings.
fn place(set: &mut [Setting], on: &[usize], desks: &[Desk]) {
    for s in set.iter_mut() {
        s.at = None;
    }
    if on.len() > 1 {
        for (&i, d) in on.iter().zip(desks) {
            set[i].at = Some((d.0, d.1));
        }
    }
}

impl View {
    /// The screens' groups, under the brightness and the text size.
    pub fn paint_screens(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        let n = self.disp.screens.len();
        if n == 0 {
            y = self.heading(cv, x, y, w, "lite.settings.screens");
            return self.info_row(cv, x, y, w, "lite.settings.screens", i18n::t("lite.settings.screens"), i18n::t("lite.settings.screens.none"), Pos::Only);
        }
        let (on, desks) = self.disp.desks();
        if on.len() > 1 {
            y = self.heading(cv, x, y, w, "lite.settings.screens.arrange");
            let inner = w - 2.0 * PAD_X;
            let p = self.row(cv, x, y, w, "lite.settings.screens.arrange", i18n::t("lite.settings.screens"), i18n::t("lite.settings.screens.arrange.desc"), (inner, MAP_H), Pos::Only, None);
            self.disp.map.layout(p.control, &desks);
            let labels: Vec<String> = on.iter().map(|&i| self.disp.screens[i].title()).collect();
            let chosen = on.iter().position(|&i| self.disp.screens[i].focused).unwrap_or(0);
            self.disp.map.paint(cv, &mut self.text, &labels, chosen, |_| 0.0);
            self.body_hits.push((p.control, Hit::Screen(ScreenHit::Map)));
            y += p.r.3 + GROUP_GAP;
        }
        for i in 0..n {
            let s = self.disp.screens[i].clone();
            let title = if s.title() == s.name { s.name.clone() } else { format!("{} · {}", s.title(), s.name) };
            let mark: R = (x, y, w, layout::HEADING_H);
            if i == 0 {
                self.mark_row("lite.settings.screens", mark);
            }
            y += layout::heading(cv, &mut self.text, x, y, w, &title);
            let mut rows: Vec<ScreenHit> = Vec::with_capacity(4);
            if n > 1 {
                rows.push(ScreenHit::On(i));
            }
            if let Some(m) = s.mode {
                rows.push(ScreenHit::Scale(i));
                rows.push(ScreenHit::Size(i));
                if s.rates((m.width, m.height)).len() > 1 {
                    rows.push(ScreenHit::Rate(i));
                }
            }
            let last = rows.len();
            for (k, h) in rows.into_iter().enumerate() {
                y = self.screen_row(cv, x, y, w, &s, h, Pos::of(k, last));
            }
            y += GROUP_GAP;
        }
        y - GROUP_GAP
    }

    #[allow(clippy::too_many_arguments)]
    fn screen_row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, s: &Screen, h: ScreenHit, pos: Pos) -> f32 {
        let hit = Hit::Screen(h);
        let (key, desc) = match h {
            ScreenHit::On(i) => {
                let free = self.disp.may_toggle(i);
                let key = "lite.settings.screens.use";
                let desc = if free { "" } else { i18n::t("lite.settings.screens.last") };
                let p = self.row(cv, x, y, w, key, i18n::t(key), desc, (SWITCH_W, SWITCH_H), pos, free.then_some(hit));
                widgets::switch(cv, p.control.0, p.control.1, if s.on { 1.0 } else { 0.0 });
                if free {
                    self.body_hits.push((p.r, hit));
                }
                return y + p.r.3;
            }
            ScreenHit::Scale(_) => ("lite.settings.screens.scale", i18n::t("lite.settings.screens.scale.desc").to_string()),
            ScreenHit::Size(_) => ("lite.settings.screens.resolution", String::new()),
            _ => ("lite.settings.screens.rate", String::new()),
        };
        let (labels, now) = self.disp.choices(h);
        let label = now.and_then(|n| labels.get(n)).cloned().unwrap_or_else(|| {
            // A screen that offers no list (another session's window) only says its size.
            s.mode.map_or(String::new(), |m| format!("{} × {}", m.width, m.height))
        });
        if labels.len() < 2 {
            let lw = (self.text.width(&label, 13.5, Weight::Regular) + 4.0).min(w - 2.0 * PAD_X);
            let p = self.row(cv, x, y, w, key, i18n::t(key), "", (lw, 20.0), pos, None);
            self.text.draw_fit(cv, &label, p.control.0, p.control.1 + 15.0, 13.5, Weight::Regular, fg(), lw);
            return y + p.r.3;
        }
        let cw = 240.0f32.min(w - 2.0 * PAD_X);
        let p = self.row(cv, x, y, w, key, i18n::t(key), &desc, (cw, CONTROL_H), pos, None);
        let open = self.menu.as_ref().is_some_and(|m| m.1 == crate::MenuKind::Screen(h));
        Select::new(&label).open(open).paint(cv, &mut self.text, p.control, self.fx.get(hit));
        self.body_hits.push((p.control, hit));
        y + p.r.3
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_core::displays::Mode;

    fn screen(name: &str, on: bool, rect: Desk, scale: f32) -> Screen {
        let mode = Mode { width: (rect.2 as f32 * scale) as u32, height: (rect.3 as f32 * scale) as u32, refresh: 60_000 };
        let small = Mode { width: 1280, height: 720, refresh: 60_000 };
        Screen {
            name: name.into(),
            make: name.into(),
            model: "Test".into(),
            serial: "1".into(),
            on,
            mode: on.then_some(mode),
            modes: vec![mode, small],
            scale,
            turned: false,
            rect,
            focused: false,
        }
    }

    #[test]
    fn choices_say_the_room_they_leave() {
        let p = Page { screens: vec![screen("eDP-1", true, (0, 0, 1536, 960), 2.0)], ..Page::default() };
        let (labels, now) = p.choices(ScreenHit::Scale(0));
        assert_eq!(labels[now.unwrap()], "200% · 1536 × 960");
        assert_eq!(labels[0], "100% · 3072 × 1920");
        assert_eq!(p.choices(ScreenHit::Size(0)), (vec!["3072 × 1920".to_string(), "1280 × 720".into()], Some(0)));
        assert_eq!((hertz(60_000), hertz(59_997), hertz(143_856)), ("60 Hz".into(), "60 Hz".into(), "143.86 Hz".into()));
    }

    #[test]
    fn the_last_screen_cannot_be_turned_off() {
        let mut p = Page { screens: vec![screen("eDP-1", true, (0, 0, 1536, 960), 2.0), screen("DP-1", false, (0, 0, 1920, 1080), 1.0)], ..Page::default() };
        assert!(!p.may_toggle(0) && p.may_toggle(1));
        p.toggle(0);
        assert!(!p.asking());
    }

    #[test]
    fn places_are_only_for_several() {
        let mut set = Page { screens: vec![screen("a", true, (0, 0, 100, 100), 1.0), screen("b", true, (100, 0, 100, 100), 1.0)], ..Page::default() }.settings();
        assert_eq!(set[1].at, Some((100, 0)));
        place(&mut set, &[0], &[(0, 0, 100, 100)]);
        assert_eq!((set[0].at, set[1].at), (None, None));
    }
}
