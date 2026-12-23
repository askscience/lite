//! Whether somebody is at the computer (`ext-idle-notify-v1`), for what may stop when
//! nobody looks (a moving wallpaper).
//!
//! [`Idle`] lives on a private event queue of the app's connection: its events wake the
//! app's loop like any other, and [`Idle::now`] reads them (call it in `tick`). It costs
//! nothing in between. A film that keeps the screen on ([`crate::app::App::keeps_awake`])
//! counts as somebody there.

use std::time::Duration;

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat, wl_surface::WlSurface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

#[derive(Default)]
struct State {
    idle: bool,
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<WlSeat, ()> for State {
    fn event(_: &mut Self, _: &WlSeat, _: <WlSeat as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<ExtIdleNotifierV1, ()> for State {
    fn event(_: &mut Self, _: &ExtIdleNotifierV1, _: <ExtIdleNotifierV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<ExtIdleNotificationV1, ()> for State {
    fn event(st: &mut Self, _: &ExtIdleNotificationV1, ev: ext_idle_notification_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            ext_idle_notification_v1::Event::Idled => st.idle = true,
            ext_idle_notification_v1::Event::Resumed => st.idle = false,
            _ => {}
        }
    }
}

/// Says when there was no input for a while.
pub struct Idle {
    queue: EventQueue<State>,
    state: State,
    notifier: ExtIdleNotifierV1,
    timer: ExtIdleNotificationV1,
}

impl Idle {
    /// Nobody there after `after` without input. `surface` is any of the app's: it
    /// gives the connection. `None` where the compositor cannot tell.
    pub fn new(surface: &WlSurface, after: Duration) -> Option<Idle> {
        let conn = Connection::from_backend(surface.backend().upgrade()?);
        let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
        let qh = queue.handle();
        let seat: WlSeat = globals.bind(&qh, 1..=1, ()).ok()?;
        let notifier: ExtIdleNotifierV1 = globals.bind(&qh, 1..=1, ()).ok()?;
        let timer = notifier.get_idle_notification(after.as_millis().min(u32::MAX as u128) as u32, &seat, &qh, ());
        let _ = conn.flush();
        Some(Idle { queue, state: State::default(), notifier, timer })
    }

    /// Whether nobody is there now.
    pub fn now(&mut self) -> bool {
        let _ = self.queue.dispatch_pending(&mut self.state);
        self.state.idle
    }
}

impl Drop for Idle {
    fn drop(&mut self) {
        self.timer.destroy();
        self.notifier.destroy();
        let _ = self.queue.flush();
    }
}
