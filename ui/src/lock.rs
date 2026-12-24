//! Locking the session (`ext-session-lock-v1`).
//!
//! An app that says so ([`App::locks_session`]) locks the session when it starts: the
//! compositor hides everything, gives the keyboard and the pointer to this app only
//! and stays locked until
//! [`Cx::unlock_session`], also when the app dies (sway then shows a plain color,
//! and a new program may take the lock over). The runtime makes one surface for each
//! output, also for one plugged in later, and the app paints them like any other
//! ([`Cx::lock_surfaces`]); [`App::session_lock`] says what became of it.
//!
//! No other part of the runtime can unlock: a message, a closed output or a lost
//! focus change nothing here.

use wayland_client::globals::GlobalList;
use wayland_client::protocol::{
    wl_output::{self, WlOutput},
    wl_registry::{self, WlRegistry},
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1::ExtSessionLockManagerV1,
    ext_session_lock_surface_v1::{self, ExtSessionLockSurfaceV1},
    ext_session_lock_v1::{self, ExtSessionLockV1},
};

use crate::app::{App, Cx, Id, Runtime, Win};

/// What the compositor said about the lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockEvent {
    /// The session is locked: nothing of it shows on any output.
    Locked,
    /// Not locked: another program holds the lock, or the compositor refused.
    Refused,
    /// The lock ended without [`Cx::unlock_session`] (the compositor's decision).
    Finished,
}

struct Output {
    /// Its registry name.
    name: u32,
    wl: WlOutput,
    id: Id,
}

/// The lock part of the runtime's state.
#[derive(Default)]
pub struct Lock {
    registry: Option<WlRegistry>,
    /// The compositor's outputs: registry name and version.
    outputs: Vec<(u32, u32)>,
    lock: Option<ExtSessionLockV1>,
    locked: bool,
    surfaces: Vec<Output>,
    /// Something went to the compositor that must reach it before the app ends.
    pub(crate) sync: bool,
}

/// User data of an output bound for a lock surface.
pub struct LockOutput;

impl<A: App> Cx<A> {
    /// Remembers what a lock needs; nothing is bound until one is asked for.
    pub(crate) fn bind_lock(&mut self, globals: &GlobalList) {
        self.lock.registry = Some(globals.registry().clone());
        self.lock.outputs = globals.contents().with_list(|l| l.iter().filter(|g| g.interface == WlOutput::interface().name).map(|g| (g.name, g.version)).collect());
    }

    /// Asks the compositor to lock the session. False when it has no session lock;
    /// else [`App::session_lock`] tells the outcome.
    pub(crate) fn lock_session(&mut self, globals: &GlobalList) -> bool {
        if self.lock.lock.is_some() {
            return true;
        }
        let Ok(mgr) = globals.bind::<ExtSessionLockManagerV1, _, _>(&self.qh, 1..=1, ()) else { return false };
        self.lock.lock = Some(mgr.lock(&self.qh, ()));
        mgr.destroy();
        for (name, version) in self.lock.outputs.clone() {
            self.lock_output(name, version);
        }
        true
    }

    /// Ends the lock: the session shows again. The app may then [`Cx::quit`]; the
    /// runtime makes sure the compositor has heard first. Does nothing unless the
    /// compositor said [`LockEvent::Locked`].
    pub fn unlock_session(&mut self) -> bool {
        if !self.lock.locked {
            return false;
        }
        let Some(l) = self.lock.lock.take() else { return false };
        l.unlock_and_destroy();
        self.lock.locked = false;
        self.lock.sync = true;
        for o in std::mem::take(&mut self.lock.surfaces) {
            self.destroy(o.id);
            release(o.wl);
        }
        true
    }

    /// The surfaces of the lock, one for each output.
    pub fn lock_surfaces(&self) -> impl Iterator<Item = Id> + '_ {
        self.lock.surfaces.iter().map(|o| o.id)
    }

    pub fn is_locked(&self) -> bool {
        self.lock.locked
    }

    fn lock_output(&mut self, name: u32, version: u32) {
        let (Some(reg), Some(lock)) = (self.lock.registry.clone(), self.lock.lock.clone()) else { return };
        let wl: WlOutput = reg.bind(name, version.min(4), &self.qh, LockOutput);
        let (id, surface, ui, frac) = self.next_surface();
        let ls = lock.get_lock_surface(&surface, &wl, &self.qh, id);
        self.put(id, Win { ui, layer: None, window: None, lock: Some(ls), configured: false, enter: None, frac, tint: None });
        self.lock.surfaces.push(Output { name, wl, id });
    }

    fn unlock_output(&mut self, name: u32) {
        if let Some(i) = self.lock.surfaces.iter().position(|o| o.name == name) {
            let o = self.lock.surfaces.remove(i);
            self.destroy(o.id);
            release(o.wl);
        }
    }
}

fn release(o: WlOutput) {
    if o.version() >= 3 {
        o.release();
    }
}

impl<A: App> Runtime<A> {
    /// An output came or went.
    pub(crate) fn lock_registry(&mut self, ev: &wl_registry::Event) {
        match ev {
            wl_registry::Event::Global { name, interface, version } if interface == WlOutput::interface().name => {
                self.cx.lock.outputs.push((*name, *version));
                if self.cx.lock.lock.is_some() {
                    self.cx.lock_output(*name, *version);
                }
            }
            wl_registry::Event::GlobalRemove { name } => {
                self.cx.lock.outputs.retain(|o| o.0 != *name);
                self.cx.unlock_output(*name);
            }
            _ => {}
        }
    }
}

impl<A: App> Dispatch<ExtSessionLockManagerV1, ()> for Runtime<A> {
    fn event(_: &mut Self, _: &ExtSessionLockManagerV1, _: <ExtSessionLockManagerV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl<A: App> Dispatch<WlOutput, LockOutput> for Runtime<A> {
    fn event(_: &mut Self, _: &WlOutput, _: wl_output::Event, _: &LockOutput, _: &Connection, _: &QueueHandle<Self>) {}
}

impl<A: App> Dispatch<ExtSessionLockV1, ()> for Runtime<A> {
    fn event(rt: &mut Self, l: &ExtSessionLockV1, event: ext_session_lock_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if rt.cx.lock.lock.as_ref() != Some(l) {
            return;
        }
        let ev = match event {
            ext_session_lock_v1::Event::Locked => {
                rt.cx.lock.locked = true;
                LockEvent::Locked
            }
            ext_session_lock_v1::Event::Finished => {
                let was = std::mem::take(&mut rt.cx.lock.locked);
                rt.cx.lock.lock = None;
                rt.cx.lock.sync = true;
                for o in std::mem::take(&mut rt.cx.lock.surfaces) {
                    rt.cx.destroy(o.id);
                    release(o.wl);
                }
                if was {
                    l.unlock_and_destroy();
                    LockEvent::Finished
                } else {
                    l.destroy();
                    LockEvent::Refused
                }
            }
            _ => return,
        };
        rt.with(|app, cx| app.session_lock(cx, ev));
    }
}

impl<A: App> Dispatch<ExtSessionLockSurfaceV1, Id> for Runtime<A> {
    fn event(rt: &mut Self, s: &ExtSessionLockSurfaceV1, event: ext_session_lock_surface_v1::Event, id: &Id, _: &Connection, _: &QueueHandle<Self>) {
        let ext_session_lock_surface_v1::Event::Configure { serial, width, height } = event else { return };
        s.ack_configure(serial);
        let id = *id;
        let Some(w) = rt.cx.win(id).filter(|w| w.lock.as_ref() == Some(s)) else { return };
        let first = !w.configured;
        let changed = w.ui.resize(width, height);
        w.configured = true;
        if changed || first {
            rt.with(|app, cx| app.configured(cx, id, width, height));
        }
    }
}
