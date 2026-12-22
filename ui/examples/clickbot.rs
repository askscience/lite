//! A virtual mouse for input tests in a private headless sway (or SwayFX):
//! it drives the compositor's real seat through `zwlr_virtual_pointer_v1`, so
//! the app under test gets the same wl_pointer events a mouse would give it.
//!
//! `cargo run -p lite-ui --example clickbot -- W H` with `W H` the output size
//! in logical pixels, then commands on stdin, one per line; each answers `ok`
//! once the compositor has handled it:
//!
//! - `move X Y`: the pointer jumps to (X, Y) (output coordinates, logical px)
//! - `glide X Y N`: N small steps from where the pointer is to (X, Y), 4 ms apart
//! - `press [B]` / `release [B]`: button B (272 left, the default; 273 right)
//! - `click X Y [HOLD]`: glide there in 6 steps, press, wait HOLD ms (default 60), release
//! - `tap X Y`: jump there and click in the same frame, as a touchpad tap does
//! - `wheel DY`: a vertical scroll step
//! - `sleep MS`
//!
//! Never point it at the live session: it moves the real cursor.

use std::io::BufRead;
use std::time::{Duration, Instant};

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_pointer::{Axis, ButtonState};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

struct State;

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as wayland_client::Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
macro_rules! ignore {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for State {
            fn event(_: &mut Self, _: &$t, _: <$t as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}
ignore!(WlSeat, ZwlrVirtualPointerManagerV1, ZwlrVirtualPointerV1);

fn main() {
    let args: Vec<u32> = std::env::args().skip(1).filter_map(|a| a.parse().ok()).collect();
    let (ew, eh) = (args.first().copied().unwrap_or(1920), args.get(1).copied().unwrap_or(1080));
    let conn = Connection::connect_to_env().expect("WAYLAND_DISPLAY");
    let (globals, mut queue) = registry_queue_init::<State>(&conn).expect("registry");
    let qh = queue.handle();
    let seat: WlSeat = globals.bind(&qh, 1..=7, ()).expect("wl_seat");
    let mgr: ZwlrVirtualPointerManagerV1 = globals.bind(&qh, 1..=2, ()).expect("zwlr_virtual_pointer_manager_v1");
    let vp = mgr.create_virtual_pointer(Some(&seat), &qh, ());
    let mut st = State;
    queue.roundtrip(&mut st).ok();
    let t0 = Instant::now();
    let now = || t0.elapsed().as_millis() as u32;
    let mut at = (0.0f64, 0.0f64);
    let jump = |x: f64, y: f64| {
        vp.motion_absolute(now(), (x.max(0.0) * 1000.0) as u32, (y.max(0.0) * 1000.0) as u32, ew * 1000, eh * 1000);
        vp.frame();
    };
    let button = |b: u32, down: bool| {
        vp.button(now(), b, if down { ButtonState::Pressed } else { ButtonState::Released });
        vp.frame();
    };
    let mut sync = |q: &mut wayland_client::EventQueue<State>| {
        q.roundtrip(&mut st).ok();
    };
    let glide = |from: (f64, f64), to: (f64, f64), n: u32| {
        for i in 1..=n.max(1) {
            let k = i as f64 / n.max(1) as f64;
            jump(from.0 + (to.0 - from.0) * k, from.1 + (to.1 - from.1) * k);
            conn.flush().ok();
            std::thread::sleep(Duration::from_millis(4));
        }
    };
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let w: Vec<&str> = line.split_whitespace().collect();
        let num = |i: usize, d: f64| w.get(i).and_then(|s| s.parse::<f64>().ok()).unwrap_or(d);
        match w.first().copied() {
            Some("move") => {
                at = (num(1, 0.0), num(2, 0.0));
                jump(at.0, at.1);
            }
            Some("glide") => {
                let to = (num(1, 0.0), num(2, 0.0));
                glide(at, to, num(3, 6.0) as u32);
                at = to;
            }
            Some("press") => button(num(1, 272.0) as u32, true),
            Some("release") => button(num(1, 272.0) as u32, false),
            Some("click") => {
                let to = (num(1, 0.0), num(2, 0.0));
                glide(at, to, 6);
                at = to;
                button(272, true);
                conn.flush().ok();
                std::thread::sleep(Duration::from_millis(num(3, 60.0) as u64));
                button(272, false);
            }
            Some("tap") => {
                at = (num(1, 0.0), num(2, 0.0));
                vp.motion_absolute(now(), (at.0 * 1000.0) as u32, (at.1 * 1000.0) as u32, ew * 1000, eh * 1000);
                vp.button(now(), 272, ButtonState::Pressed);
                vp.frame();
                vp.button(now(), 272, ButtonState::Released);
                vp.frame();
            }
            Some("wheel") => {
                vp.axis(now(), Axis::VerticalScroll, num(1, 15.0));
                vp.frame();
            }
            Some("sleep") => std::thread::sleep(Duration::from_millis(num(1, 0.0) as u64)),
            Some(_) | None => {}
        }
        sync(&mut queue);
        println!("ok");
    }
    vp.destroy();
    queue.roundtrip(&mut st).ok();
}
