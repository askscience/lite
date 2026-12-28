//! Where one is writing, told to a phone.
//!
//! On a phone (`LITE_UI_PHONE=1`, set by lite-phone-shell) the keyboard is a part of the
//! screen that comes when there is something to write in. So the controls that take text
//! say where they are while they have the focus, as they do for
//! the keyboard ([`crate::access`]), and the runtime tells the
//! compositor with `text-input-v3`: enabled with that place, or disabled. The text itself
//! comes as keys, as from any keyboard.
//!
//! On a computer nothing is told: an input method there would take that for a promise to
//! understand what it composes.

use std::cell::Cell;
use std::sync::OnceLock;

use wayland_client::globals::GlobalList;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::text_input::zv3::client::{zwp_text_input_manager_v3::ZwpTextInputManagerV3, zwp_text_input_v3 as ti};

use crate::app::{App, Cx, Id, Runtime};
use crate::canvas::Canvas;
use crate::geom::R;

/// Whether this runs on a phone.
pub(crate) fn phone() -> bool {
    static P: OnceLock<bool> = OnceLock::new();
    *P.get_or_init(|| std::env::var_os("LITE_UI_PHONE").is_some())
}

thread_local! {
    static PAINTED: Cell<Option<R>> = const { Cell::new(None) };
}

/// The control painted in `r` says what it is: one that takes the text typed now counts.
pub(crate) fn seen(cv: &Canvas, r: R, info: &crate::access::Info) {
    if phone() && info.on && info.role.is_some_and(crate::access::Role::types) {
        PAINTED.set(Some(cv.on_surface(r).0));
    }
}

/// What the frame just painted in `areas` says, after `old`: the field it painted, the
/// old one when it painted something else, none when it painted over it.
pub(crate) fn after(old: Option<R>, areas: impl Iterator<Item = R>) -> Option<R> {
    PAINTED.take().or_else(|| old.filter(|o| !{ areas }.any(|a| a.0 < o.0 + o.2 && o.0 < a.0 + a.2 && a.1 < o.1 + o.3 && o.1 < a.1 + a.3)))
}

/// The compositor's ear for it.
#[derive(Default)]
pub(crate) struct Written {
    input: Option<ti::ZwpTextInputV3>,
    on: Option<WlSurface>,
    told: Option<(i32, i32, i32, i32)>,
}

impl<A: App> Cx<A> {
    pub(crate) fn bind_written(&mut self, globals: &GlobalList) {
        if phone() {
            let m: Option<ZwpTextInputManagerV3> = globals.bind(&self.qh, 1..=1, ()).ok();
            self.written.input = m.map(|m| m.get_text_input(self.seat(), &self.qh, ()));
        }
    }

    /// Tells where one writes on the window with the keyboard, when that changed.
    pub(crate) fn tell_written(&mut self) {
        if self.written.input.is_none() || self.written.on.is_none() {
            return;
        }
        let r = self.keyboard_on.and_then(|id: Id| self.win(id)).and_then(|w| w.ui.written);
        let r = r.map(|r| (r.0 as i32, r.1 as i32, r.2.ceil() as i32, r.3.ceil() as i32));
        let Written { input: Some(i), told, .. } = &mut self.written else { return };
        if *told == r {
            return;
        }
        match r {
            Some((x, y, w, h)) => {
                i.enable();
                i.set_cursor_rectangle(x, y, w, h);
            }
            None => i.disable(),
        }
        i.commit();
        *told = r;
    }
}

impl<A: App> Dispatch<ZwpTextInputManagerV3, ()> for Runtime<A> {
    fn event(_: &mut Self, _: &ZwpTextInputManagerV3, _: <ZwpTextInputManagerV3 as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl<A: App> Dispatch<ti::ZwpTextInputV3, ()> for Runtime<A> {
    fn event(rt: &mut Self, _: &ti::ZwpTextInputV3, event: ti::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let w = &mut rt.cx.written;
        match event {
            // Each surface starts with nothing told.
            ti::Event::Enter { surface } => (w.on, w.told) = (Some(surface), None),
            ti::Event::Leave { .. } => (w.on, w.told) = (None, None),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_stays_until_something_is_painted_over_it() {
        let f = Some((10.0, 10.0, 100.0, 30.0));
        assert_eq!(after(f, [(0.0, 60.0, 200.0, 20.0)].into_iter()), f);
        assert_eq!(after(f, [(0.0, 0.0, 200.0, 20.0)].into_iter()), None);
        PAINTED.set(Some((1.0, 2.0, 3.0, 4.0)));
        assert_eq!(after(f, [(0.0, 0.0, 200.0, 20.0)].into_iter()), Some((1.0, 2.0, 3.0, 4.0)));
        assert_eq!(after(None, [].into_iter()), None);
    }
}
