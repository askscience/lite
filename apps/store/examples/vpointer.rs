//! A virtual pointer that stays: for scripted clicks in a headless sway, where
//! `wlrctl` makes a new pointer per command and the app never sees it enter.
//! Test tooling only (docs/store.md, "Screenshots").
//!
//! ```sh
//! mkfifo /tmp/p; cargo run -p lite-store --example vpointer 1024 600 < /tmp/p &
//! exec 3>/tmp/p; echo "move 200 175" >&3; echo click >&3; echo "scroll 300" >&3
//! ```

use std::io::BufRead;

use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols_wlr::virtual_pointer::v1::client::{zwlr_virtual_pointer_manager_v1 as mgr, zwlr_virtual_pointer_v1 as vp};

#[derive(Default)]
struct State {
    seat: Option<wl_seat::WlSeat>,
    manager: Option<mgr::ZwlrVirtualPointerManagerV1>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(s: &mut Self, r: &wl_registry::WlRegistry, e: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, version } = e {
            match interface.as_str() {
                "wl_seat" => s.seat = Some(r.bind(name, version.min(7), qh, ())),
                "zwlr_virtual_pointer_manager_v1" => s.manager = Some(r.bind(name, version.min(2), qh, ())),
                _ => {}
            }
        }
    }
}

wayland_client::delegate_noop!(State: ignore wl_seat::WlSeat);
wayland_client::delegate_noop!(State: ignore mgr::ZwlrVirtualPointerManagerV1);
wayland_client::delegate_noop!(State: ignore vp::ZwlrVirtualPointerV1);

fn main() {
    let args: Vec<u32> = std::env::args().skip(1).filter_map(|a| a.parse().ok()).collect();
    let (w, h) = (args.first().copied().unwrap_or(1024), args.get(1).copied().unwrap_or(600));
    let conn = Connection::connect_to_env().expect("no Wayland display");
    let mut q = conn.new_event_queue();
    let qh = q.handle();
    conn.display().get_registry(&qh, ());
    let mut s = State::default();
    q.roundtrip(&mut s).expect("roundtrip");
    let m = s.manager.clone().expect("no zwlr_virtual_pointer_manager_v1");
    let p = m.create_virtual_pointer(s.seat.as_ref(), &qh, ());
    q.roundtrip(&mut s).expect("roundtrip");
    let t0 = std::time::Instant::now();
    let now = || t0.elapsed().as_millis() as u32;
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let f: Vec<&str> = line.split_whitespace().collect();
        match f.as_slice() {
            ["move", x, y] => {
                let (x, y) = (x.parse().unwrap_or(0), y.parse().unwrap_or(0));
                p.motion_absolute(now(), x, y, w, h);
            }
            ["click"] | ["click", _] => {
                let button = if f.get(1) == Some(&"right") { 0x111 } else { 0x110 };
                p.button(now(), button, wayland_client::protocol::wl_pointer::ButtonState::Pressed);
                p.frame();
                let _ = q.roundtrip(&mut s);
                std::thread::sleep(std::time::Duration::from_millis(40));
                p.button(now(), button, wayland_client::protocol::wl_pointer::ButtonState::Released);
            }
            ["scroll", dy] => {
                p.axis(now(), wayland_client::protocol::wl_pointer::Axis::VerticalScroll, dy.parse().unwrap_or(0.0));
            }
            _ => continue,
        }
        p.frame();
        let _ = q.roundtrip(&mut s);
    }
    p.destroy();
    let _ = q.roundtrip(&mut s);
}
