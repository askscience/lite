//! The outputs as they come and go: surfaces that stay ([`Cx::keep`]), a surface on
//! every output ([`Cx::cover_outputs`]), the logical size of the first one.
//!
//! The compositor closes the layer surfaces of an output that is turned off or
//! unplugged. A panel that belongs to the desktop and not to one output (the bar, the
//! dock, a widget) asks to be kept: the runtime makes it again, under the same [`Id`],
//! on an output that is there, at once or as soon as there is one. sway up to 1.11 says
//! nothing when an output is turned off with a layer surface on it (the surface just
//! never shows again), so the runtime remembers which output each surface entered and
//! closes them itself when that output goes.

use wayland_client::protocol::{wl_output::WlOutput, wl_registry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1;
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::{self, ZxdgOutputV1};

use crate::app::{App, Cx, Id, LayerSpec, Runtime};

/// How often a surface closed at once is made again before waiting for an output.
const TRIES: u8 = 2;

/// An output of the compositor.
struct Output {
    /// Its registry name.
    name: u32,
    /// The compositor's name for it (`eDP-1`), as sway's IPC gives it.
    title: String,
    wl: WlOutput,
}

/// The outputs' part of the runtime's state.
#[derive(Default)]
pub(crate) struct Outputs {
    /// The compositor's outputs; the size of the first stands for "the screen".
    list: Vec<Output>,
    /// The output each surface entered last.
    on: Vec<(Id, WlOutput)>,
    manager: Option<ZxdgOutputManagerV1>,
    xdg: Option<ZxdgOutputV1>,
    /// Its size on the desk, logical pixels ((0, 0) until known).
    pub(crate) logical: (u32, u32),
    /// What to show on every output, and what is there.
    cover: Option<LayerSpec>,
    covers: Vec<Id>,
    /// Surfaces that stay: how to make each again.
    kept: Vec<(Id, LayerSpec)>,
    /// Those without an output now, and how often one was tried.
    lost: Vec<(Id, u8)>,
}

impl Outputs {
    /// Whether `id` waits for an output: no other surface may take its number.
    pub(crate) fn reserved(&self, id: Id) -> bool {
        self.lost.iter().any(|l| l.0 == id)
    }

    pub(crate) fn forget(&mut self, id: Id) {
        self.kept.retain(|k| k.0 != id);
        self.lost.retain(|l| l.0 != id);
        self.covers.retain(|c| *c != id);
        self.on.retain(|o| o.0 != id);
    }

    /// Whether `o` is the output whose size counts.
    pub(crate) fn is_first(&self, o: &WlOutput) -> bool {
        self.list.first().is_some_and(|f| f.wl == *o)
    }

    /// The compositor calls `o` `title`.
    pub(crate) fn named(&mut self, o: &WlOutput, title: String) {
        if let Some(x) = self.list.iter_mut().find(|x| x.wl == *o) {
            x.title = title;
        }
    }

    /// Surface `id` shows on `o`.
    pub(crate) fn entered(&mut self, id: Id, o: &WlOutput) {
        self.on.retain(|x| x.0 != id);
        self.on.push((id, o.clone()));
    }
}

fn release(o: &WlOutput) {
    if o.version() >= 3 {
        o.release();
    }
}

impl<A: App> Cx<A> {
    /// Reads the outputs there are and follows the first one.
    pub(crate) fn bind_outputs(&mut self, globals: &wayland_client::globals::GlobalList) {
        self.outputs.manager = globals.bind(&self.qh, 1..=3, ()).ok();
        let names: Vec<(u32, u32)> = globals.contents().with_list(|l| l.iter().filter(|g| g.interface == WlOutput::interface().name).map(|g| (g.name, g.version)).collect());
        for (name, version) in names {
            self.bind_output(name, version);
        }
    }

    fn bind_output(&mut self, name: u32, version: u32) -> Option<WlOutput> {
        let wl: WlOutput = self.registry()?.bind(name, version.min(4), &self.qh, ());
        self.outputs.list.push(Output { name, title: String::new(), wl: wl.clone() });
        self.follow_first();
        Some(wl)
    }

    fn follow_first(&mut self) {
        if self.outputs.xdg.is_some() {
            return;
        }
        let Some(wl) = self.outputs.list.first().map(|o| o.wl.clone()) else { return };
        self.outputs.xdg = self.outputs.manager.as_ref().map(|m| m.get_xdg_output(&wl, &self.qh, ()));
    }

    /// Whether the compositor has an output to follow.
    pub(crate) fn has_output(&self) -> bool {
        !self.outputs.list.is_empty()
    }

    /// Keeps layer surface `id`, made with `spec`: when its output goes away it is
    /// made again on another, with the same id. The app hears of it through
    /// [`App::reopened`], not [`App::closed`].
    pub fn keep(&mut self, id: Id, spec: LayerSpec) {
        self.outputs.kept.retain(|k| k.0 != id);
        self.outputs.kept.push((id, spec));
    }

    /// A kept layer surface ([`Cx::keep`]).
    pub fn create_kept(&mut self, spec: LayerSpec) -> Id {
        let id = self.create(spec);
        self.keep(id, spec);
        id
    }

    /// Puts a surface like `spec` on every output, also on one that comes later. The
    /// app paints each at its own size.
    pub fn cover_outputs(&mut self, spec: LayerSpec) {
        self.outputs.cover = Some(spec);
        let all: Vec<WlOutput> = self.outputs.list.iter().map(|o| o.wl.clone()).collect();
        for wl in all {
            self.cover(&wl);
        }
    }

    /// Creates a layer surface on the output the compositor calls `name` (`eDP-1`), or
    /// where it likes when there is none.
    pub fn create_named(&mut self, spec: LayerSpec, name: &str) -> Id {
        let wl = self.outputs.list.iter().find(|o| o.title == name).map(|o| o.wl.clone());
        self.create_on(spec, wl.as_ref())
    }

    /// The surfaces made by [`Cx::cover_outputs`].
    pub fn covers(&self) -> impl Iterator<Item = Id> + '_ {
        self.outputs.covers.iter().copied()
    }

    fn cover(&mut self, wl: &WlOutput) {
        let Some(spec) = self.outputs.cover else { return };
        let id = self.create_on(spec, Some(wl));
        self.outputs.covers.push(id);
        self.outputs.on.push((id, wl.clone()));
    }
}

impl<A: App> Runtime<A> {
    /// An output came or went.
    pub(crate) fn outputs_registry(&mut self, ev: &wl_registry::Event) {
        match ev {
            wl_registry::Event::Global { name, interface, version } if interface == WlOutput::interface().name => {
                if let Some(wl) = self.cx.bind_output(*name, *version) {
                    self.cx.cover(&wl);
                }
                for l in &mut self.cx.outputs.lost {
                    l.1 = 0;
                }
                self.reopen_lost();
            }
            wl_registry::Event::GlobalRemove { name } => {
                let o = &mut self.cx.outputs;
                let Some(i) = o.list.iter().position(|x| x.name == *name) else { return };
                let wl = o.list.remove(i).wl;
                if i == 0 {
                    // The next one stands for the screen now.
                    if let Some(x) = o.xdg.take() {
                        x.destroy();
                    }
                    self.cx.follow_first();
                }
                // Layer surfaces that were on it: closed, if the compositor did not say
                // so. A window goes to another output by itself.
                let there: Vec<Id> = self.cx.outputs.on.iter().filter(|x| x.1 == wl).map(|x| x.0).collect();
                for id in there {
                    if self.cx.win(id).is_some_and(|w| w.layer.is_some()) {
                        self.layer_closed(id);
                    }
                }
                release(&wl);
            }
            _ => {}
        }
    }

    /// Layer surface `id` is gone: made again when it is to stay, else the app hears.
    pub(crate) fn layer_closed(&mut self, id: Id) {
        if !self.surface_lost(id) {
            self.cx.destroy(id);
            self.with(|app, cx| app.closed(cx, id));
        }
    }

    /// The compositor closed layer surface `id`. True when it stays: made again now,
    /// or once there is an output.
    fn surface_lost(&mut self, id: Id) -> bool {
        let tries = self.cx.outputs.lost.iter().find(|l| l.0 == id).map_or(0, |l| l.1);
        let Some(spec) = self.cx.outputs.kept.iter().find(|k| k.0 == id).map(|k| k.1) else { return false };
        self.cx.destroy(id);
        self.cx.keep(id, spec);
        self.cx.outputs.lost.push((id, tries));
        self.reopen_lost();
        true
    }

    fn reopen_lost(&mut self) {
        if self.cx.outputs.list.is_empty() {
            return;
        }
        for (id, tries) in self.cx.outputs.lost.clone() {
            if tries >= TRIES || self.cx.exists(id) {
                continue;
            }
            let Some(spec) = self.cx.outputs.kept.iter().find(|k| k.0 == id).map(|k| k.1) else { continue };
            for l in self.cx.outputs.lost.iter_mut().filter(|l| l.0 == id) {
                l.1 += 1;
            }
            self.cx.create_at(id, spec, None);
            self.with(|app, cx| app.reopened(cx, id));
        }
    }

    /// Layer surface `id` got its size: it has an output.
    pub(crate) fn surface_found(&mut self, id: Id) {
        self.cx.outputs.lost.retain(|l| l.0 != id);
    }
}

impl<A: App> Dispatch<ZxdgOutputManagerV1, ()> for Runtime<A> {
    fn event(_: &mut Self, _: &ZxdgOutputManagerV1, _: <ZxdgOutputManagerV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl<A: App> Dispatch<ZxdgOutputV1, ()> for Runtime<A> {
    fn event(rt: &mut Self, x: &ZxdgOutputV1, event: zxdg_output_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if rt.cx.outputs.xdg.as_ref() != Some(x) {
            return;
        }
        if let zxdg_output_v1::Event::LogicalSize { width, height } = event {
            let size = (width.max(0) as u32, height.max(0) as u32);
            if size != rt.cx.outputs.logical {
                rt.cx.outputs.logical = size;
                rt.screen_changed();
            }
        }
    }
}
