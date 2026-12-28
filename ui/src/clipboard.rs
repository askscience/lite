//! The clipboard, through wlr-data-control on a second Wayland connection.
//!
//! The app runtime ([`crate::app`]) keeps the window's connection and the input
//! serials to itself, so an app cannot use `wl_data_device` there. A data-control
//! device (sway, any wlroots compositor) sets and reads the selection with no
//! focus or serial, like wl-copy does. Without it ([`Clipboard::connect`] gives
//! `None`) the app keeps its clipboard to itself.
//!
//! Reading another program's selection goes through a pipe: [`Clipboard::request`]
//! starts it, the app polls [`Clipboard::paste_fd`] and calls
//! [`Clipboard::paste_ready`] until it returns the text.
//!
//! ```ignore
//! let mut clip = Clipboard::connect();          // keep it; poll clip.fd() in App::fds
//! clip.set(selected_text);                      // copy
//! if let Some(t) = clip.request() { paste(t) }  // our own text comes at once
//! // App::fd_ready on clip.paste_fd(): if let Some(t) = clip.paste_ready() { paste(t) }
//! ```

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1::{self, ZwlrDataControlDeviceV1},
    zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
    zwlr_data_control_offer_v1::{self, ZwlrDataControlOfferV1},
    zwlr_data_control_source_v1::{self, ZwlrDataControlSourceV1},
};

const MIMES: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"];
/// Largest text taken from the clipboard. A larger one is not pasted at all: a part of it
/// would pass for the whole.
const MAX_PASTE: usize = 64 << 20;

#[derive(Default)]
struct State {
    offers: Vec<(ZwlrDataControlOfferV1, Vec<String>)>,
    selection: Option<ZwlrDataControlOfferV1>,
    /// Our own selection and its text, while we hold it.
    source: Option<(ZwlrDataControlSourceV1, String)>,
}

/// A connection to the compositor's clipboard.
pub struct Clipboard {
    conn: Connection,
    queue: EventQueue<State>,
    qh: QueueHandle<State>,
    mgr: ZwlrDataControlManagerV1,
    dev: ZwlrDataControlDeviceV1,
    fd: OwnedFd,
    st: State,
    paste: Option<(std::io::PipeReader, Vec<u8>)>,
}

impl Clipboard {
    /// Connects; `None` when the compositor has no data-control.
    pub fn connect() -> Option<Clipboard> {
        let conn = Connection::connect_to_env().ok()?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn).ok()?;
        let qh = queue.handle();
        let seat: WlSeat = globals.bind(&qh, 1..=7, ()).ok()?;
        let mgr: ZwlrDataControlManagerV1 = globals.bind(&qh, 1..=2, ()).ok()?;
        let dev = mgr.get_data_device(&seat, &qh, ());
        let mut st = State::default();
        queue.roundtrip(&mut st).ok()?;
        let fd = conn.backend().poll_fd().try_clone_to_owned().ok()?;
        Some(Clipboard { conn, queue, qh, mgr, dev, fd, st, paste: None })
    }

    /// The connection, to poll.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// The connection is readable: handle its events.
    pub fn dispatch(&mut self) {
        if let Some(g) = self.queue.prepare_read() {
            let _ = g.read();
        }
        let _ = self.queue.dispatch_pending(&mut self.st);
        let _ = self.conn.flush();
    }

    /// Makes `text` the clipboard.
    pub fn set(&mut self, text: String) {
        if let Some((old, _)) = self.st.source.take() {
            old.destroy();
        }
        let src = self.mgr.create_data_source(&self.qh, ());
        for m in MIMES {
            src.offer(m.into());
        }
        self.dev.set_selection(Some(&src));
        self.st.source = Some((src, text));
        let _ = self.conn.flush();
    }

    /// Starts reading the clipboard. `Some(text)` right away when it is ours, `None`
    /// when the text comes later through [`Clipboard::paste_ready`] (or not at all).
    pub fn request(&mut self) -> Option<String> {
        self.dispatch();
        if let Some((_, own)) = &self.st.source {
            return Some(own.clone());
        }
        let offer = self.st.selection.as_ref()?;
        let mimes = self.st.offers.iter().find(|(o, _)| o == offer).map(|(_, m)| m.as_slice()).unwrap_or(&[]);
        let mime = MIMES.iter().find(|m| mimes.iter().any(|x| x == *m))?;
        let (r, w) = std::io::pipe().ok()?;
        offer.receive(mime.to_string(), w.as_fd());
        drop(w);
        let _ = self.conn.flush();
        self.paste = Some((r, Vec::new()));
        None
    }

    /// The pipe of a paste in progress, to poll.
    pub fn paste_fd(&self) -> Option<BorrowedFd<'_>> {
        self.paste.as_ref().map(|(r, _)| r.as_fd())
    }

    /// The paste pipe is readable: the text once it is all read.
    pub fn paste_ready(&mut self) -> Option<String> {
        let (r, buf) = self.paste.as_mut()?;
        let mut chunk = [0u8; 65536];
        // Readable: one read does not block.
        let done = match r.read(&mut chunk) {
            Ok(0) | Err(_) => true,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                buf.len() > MAX_PASTE
            }
        };
        if !done {
            return None;
        }
        let (_, buf) = self.paste.take()?;
        if buf.len() > MAX_PASTE {
            return None;
        }
        Some(String::from_utf8_lossy(&buf).replace("\r\n", "\n"))
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WlSeat, ()> for State {
    fn event(_: &mut Self, _: &WlSeat, _: <WlSeat as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ZwlrDataControlManagerV1, ()> for State {
    fn event(_: &mut Self, _: &ZwlrDataControlManagerV1, _: <ZwlrDataControlManagerV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ZwlrDataControlDeviceV1, ()> for State {
    fn event(st: &mut Self, _: &ZwlrDataControlDeviceV1, event: zwlr_data_control_device_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwlr_data_control_device_v1::Event::DataOffer { id } => st.offers.push((id, Vec::new())),
            zwlr_data_control_device_v1::Event::Selection { id } => {
                // Offers other than the new selection are done with.
                st.offers.retain(|(o, _)| {
                    let keep = Some(o) == id.as_ref();
                    if !keep {
                        o.destroy();
                    }
                    keep
                });
                st.selection = id;
            }
            zwlr_data_control_device_v1::Event::PrimarySelection { id: Some(o) } if st.selection.as_ref() != Some(&o) => {
                st.offers.retain(|(x, _)| *x != o);
                o.destroy();
            }
            _ => {}
        }
    }

    event_created_child!(State, ZwlrDataControlDeviceV1, [
        zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ZwlrDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ZwlrDataControlOfferV1, ()> for State {
    fn event(st: &mut Self, offer: &ZwlrDataControlOfferV1, event: zwlr_data_control_offer_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let zwlr_data_control_offer_v1::Event::Offer { mime_type } = event {
            if let Some((_, m)) = st.offers.iter_mut().find(|(o, _)| o == offer) {
                m.push(mime_type);
            }
        }
    }
}

impl Dispatch<ZwlrDataControlSourceV1, ()> for State {
    fn event(st: &mut Self, src: &ZwlrDataControlSourceV1, event: zwlr_data_control_source_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwlr_data_control_source_v1::Event::Send { fd, .. } => {
                if let Some((_, text)) = st.source.as_ref().filter(|(s, _)| s == src) {
                    // Some programs give a pipe that does not wait: the text would arrive cut.
                    if let Ok(f) = rustix::fs::fcntl_getfl(&fd) {
                        let _ = rustix::fs::fcntl_setfl(&fd, f - rustix::fs::OFlags::NONBLOCK);
                    }
                    let mut to = std::fs::File::from(fd);
                    // What does not fit in the pipe waits for the other program, on a thread:
                    // one that hangs must not hang this one.
                    if text.len() <= 4096 {
                        let _ = to.write_all(text.as_bytes());
                    } else {
                        let text = text.clone();
                        std::thread::spawn(move || to.write_all(text.as_bytes()));
                    }
                }
            }
            zwlr_data_control_source_v1::Event::Cancelled => {
                if st.source.as_ref().is_some_and(|(s, _)| s == src) {
                    st.source = None;
                }
                src.destroy();
            }
            _ => {}
        }
    }
}
