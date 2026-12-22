//! Keeping the screen on (`idle-inhibit-unstable-v1`).
//!
//! A film is watched without touching a key: while [`App::keeps_awake`] names a
//! window, the compositor counts the session as in use as long as that window shows,
//! so it neither locks nor turns the screens off. The protocol is bound by the first
//! app that asks.

use wayland_client::globals::GlobalList;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::wp::idle_inhibit::zv1::client::{zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1, zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1};

use crate::app::{App, Cx, Id, Runtime};

#[derive(Default)]
pub struct Awake {
    mgr: Option<ZwpIdleInhibitManagerV1>,
    on: Option<(Id, ZwpIdleInhibitorV1)>,
}

impl<A: App> Cx<A> {
    /// The window `id` is about to go.
    pub(crate) fn forget_awake(&mut self, id: Id) {
        if self.awake.on.as_ref().is_some_and(|o| o.0 == id) {
            self.set_awake(None);
        }
    }

    fn set_awake(&mut self, id: Option<Id>) {
        if let Some((_, i)) = self.awake.on.take() {
            i.destroy();
        }
        let (Some(id), Some(mgr)) = (id, &self.awake.mgr) else { return };
        if let Some(s) = self.surface(id) {
            self.awake.on = Some((id, mgr.create_inhibitor(&s, &self.qh, ())));
        }
    }
}

impl<A: App> Runtime<A> {
    /// Follows what the app wants; costs a comparison a turn.
    pub(crate) fn follow_awake(&mut self, globals: &GlobalList) {
        let want = self.app.as_ref().and_then(|a| a.keeps_awake()).filter(|&id| self.cx.exists(id));
        if want == self.cx.awake.on.as_ref().map(|o| o.0) {
            return;
        }
        if self.cx.awake.mgr.is_none() {
            self.cx.awake.mgr = globals.bind(&self.cx.qh, 1..=1, ()).ok();
        }
        self.cx.set_awake(want);
    }
}

impl<A: App> Dispatch<ZwpIdleInhibitManagerV1, ()> for Runtime<A> {
    fn event(_: &mut Self, _: &ZwpIdleInhibitManagerV1, _: <ZwpIdleInhibitManagerV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl<A: App> Dispatch<ZwpIdleInhibitorV1, ()> for Runtime<A> {
    fn event(_: &mut Self, _: &ZwpIdleInhibitorV1, _: <ZwpIdleInhibitorV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
