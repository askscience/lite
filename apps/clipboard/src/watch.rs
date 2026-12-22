//! What other programs copy, through `ext-data-control-v1` or its forerunner
//! `wlr-data-control-unstable-v1` (sway has the second everywhere, the first since
//! 1.11), on a Wayland connection of its own.
//!
//! [`Watch`] says when something new was copied and reads it through a pipe, a piece
//! at a time as it comes: a slow program holds nothing up. It also gives an old item
//! back to the clipboard ([`Watch::set`]).
//!
//! Never read: a selection that carries a password manager's mark ([`SECRET`]) and
//! our own.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_ui::wayland_client::globals::{registry_queue_init, GlobalListContents};
use lite_ui::wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use lite_ui::wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use lite_ui::wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self as ext_dev, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self as ext_offer, ExtDataControlOfferV1},
    ext_data_control_source_v1::{self as ext_src, ExtDataControlSourceV1},
};
use lite_ui::wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1::{self as wlr_dev, ZwlrDataControlDeviceV1},
    zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
    zwlr_data_control_offer_v1::{self as wlr_offer, ZwlrDataControlOfferV1},
    zwlr_data_control_source_v1::{self as wlr_src, ZwlrDataControlSourceV1},
};

/// One form of what was copied.
#[derive(Clone, Debug, PartialEq)]
pub struct Format {
    pub mime: String,
    pub data: Arc<[u8]>,
}

/// The names of plain text, the best first.
pub const TEXT: [&str; 6] = ["text/plain;charset=utf-8", "text/plain;charset=UTF-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"];
pub const IMAGES: [&str; 6] = ["image/png", "image/jpeg", "image/webp", "image/bmp", "image/x-bmp", "image/gif"];
pub const FILES: &str = "text/uri-list";
/// Kept beside the text, so that copying again pastes the same: files stay files
/// in a file manager, formatted text keeps its format.
const ALSO: [&str; 3] = [FILES, "x-special/gnome-copied-files", "text/html"];
/// The marks a password manager puts on a secret (KeePassXC, Bitwarden, 1Password,
/// Firefox, `wl-copy --sensitive`; the others through a port from another system).
const SECRET: [&str; 5] =
    ["x-kde-passwordManagerHint", "org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType", "ExcludeClipboardContentFromMonitorProcessing", "Clipboard Viewer Ignore"];
/// Tells our own selection.
const OWN: &str = "application/x-lite-clipboard";
/// A program that has not given what it copied by then never will.
const PATIENCE: Duration = Duration::from_secs(10);

/// What a new selection is to us.
#[derive(Clone, Debug, PartialEq)]
pub enum Copied {
    /// It is being read; the forms come with [`Watch::read`].
    Reading,
    /// A password manager's: not looked at.
    Secret,
    /// Nothing we keep, or ours.
    Other,
    /// Its program ended or emptied the clipboard.
    Gone,
}

/// The forms to read of a selection offered as `mimes`; the first is the item itself.
pub fn wanted(mimes: &[String]) -> Option<Vec<String>> {
    let has = |m: &str| mimes.iter().any(|x| x == m);
    let first = TEXT.into_iter().chain(IMAGES).chain([FILES]).find(|m| has(m))?;
    let mut v = vec![first.to_string()];
    if !IMAGES.contains(&first) {
        v.extend(ALSO.into_iter().filter(|m| *m != first && has(m)).map(String::from));
    }
    Some(v)
}

pub fn secret(mimes: &[String]) -> bool {
    mimes.iter().any(|m| SECRET.iter().any(|s| s.eq_ignore_ascii_case(m)))
}

#[derive(Clone, PartialEq)]
enum Offer {
    Wlr(ZwlrDataControlOfferV1),
    Ext(ExtDataControlOfferV1),
}

impl Offer {
    fn receive(&self, mime: String, fd: BorrowedFd) {
        match self {
            Offer::Wlr(o) => o.receive(mime, fd),
            Offer::Ext(o) => o.receive(mime, fd),
        }
    }

    fn destroy(&self) {
        match self {
            Offer::Wlr(o) => o.destroy(),
            Offer::Ext(o) => o.destroy(),
        }
    }
}

#[derive(Clone, PartialEq)]
enum Source {
    Wlr(ZwlrDataControlSourceV1),
    Ext(ExtDataControlSourceV1),
}

impl Source {
    fn destroy(&self) {
        match self {
            Source::Wlr(s) => s.destroy(),
            Source::Ext(s) => s.destroy(),
        }
    }
}

enum Control {
    Wlr(ZwlrDataControlManagerV1, ZwlrDataControlDeviceV1),
    Ext(ExtDataControlManagerV1, ExtDataControlDeviceV1),
}

#[derive(Default)]
struct State {
    offers: Vec<(Offer, Vec<String>)>,
    selection: Option<Offer>,
    changed: bool,
    finished: bool,
    source: Option<(Source, Vec<Format>)>,
}

impl State {
    fn selected(&mut self, o: Option<Offer>) {
        // Offers other than the new selection are done with.
        self.offers.retain(|(x, _)| {
            let keep = Some(x) == o.as_ref();
            if !keep {
                x.destroy();
            }
            keep
        });
        self.selection = o;
        self.changed = true;
    }

    /// The other selection (the one of the middle button) is not kept.
    fn primary(&mut self, o: Option<Offer>) {
        let Some(o) = o.filter(|o| self.selection.as_ref() != Some(o)) else { return };
        self.offers.retain(|(x, _)| *x != o);
        o.destroy();
    }

    fn offered(&mut self, o: Offer, mime: String) {
        if let Some((_, m)) = self.offers.iter_mut().find(|(x, _)| *x == o) {
            m.push(mime);
        }
    }

    /// Another program pastes our item: a thread writes it, for the reader may be slow.
    fn send(&self, s: Source, mime: &str, fd: OwnedFd) {
        let Some((_, f)) = self.source.as_ref().filter(|(x, _)| *x == s) else { return };
        let Some(data) = data_for(f, mime) else { return };
        let _ = std::thread::Builder::new().stack_size(64 << 10).spawn(move || {
            let _ = std::fs::File::from(fd).write_all(&data);
        });
    }

    fn cancelled(&mut self, s: Source) {
        if self.source.as_ref().is_some_and(|(x, _)| *x == s) {
            self.source = None;
        }
        s.destroy();
    }
}

fn data_for(formats: &[Format], mime: &str) -> Option<Arc<[u8]>> {
    let text = |m: &str| TEXT.contains(&m);
    formats.iter().find(|f| f.mime == mime || (text(mime) && text(&f.mime))).map(|f| f.data.clone())
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WlSeat, ()> for State {
    fn event(_: &mut Self, _: &WlSeat, _: <WlSeat as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

/// The two protocols say the same with other names.
macro_rules! protocol {
    ($kind:ident: $mgr:ty, $dev:ty = $d:ident, $offer:ty = $o:ident, $src:ty = $s:ident) => {
        impl Dispatch<$mgr, ()> for State {
            fn event(_: &mut Self, _: &$mgr, _: <$mgr as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }

        impl Dispatch<$dev, ()> for State {
            fn event(st: &mut Self, _: &$dev, event: $d::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
                match event {
                    $d::Event::DataOffer { id } => st.offers.push((Offer::$kind(id), Vec::new())),
                    $d::Event::Selection { id } => st.selected(id.map(Offer::$kind)),
                    $d::Event::PrimarySelection { id } => st.primary(id.map(Offer::$kind)),
                    $d::Event::Finished => st.finished = true,
                    _ => {}
                }
            }

            event_created_child!(State, $dev, [
                $d::EVT_DATA_OFFER_OPCODE => ($offer, ()),
            ]);
        }

        impl Dispatch<$offer, ()> for State {
            fn event(st: &mut Self, offer: &$offer, event: $o::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
                if let $o::Event::Offer { mime_type } = event {
                    st.offered(Offer::$kind(offer.clone()), mime_type);
                }
            }
        }

        impl Dispatch<$src, ()> for State {
            fn event(st: &mut Self, src: &$src, event: $s::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
                match event {
                    $s::Event::Send { mime_type, fd } => st.send(Source::$kind(src.clone()), &mime_type, fd),
                    $s::Event::Cancelled => st.cancelled(Source::$kind(src.clone())),
                    _ => {}
                }
            }
        }
    };
}
protocol!(Wlr: ZwlrDataControlManagerV1, ZwlrDataControlDeviceV1 = wlr_dev, ZwlrDataControlOfferV1 = wlr_offer, ZwlrDataControlSourceV1 = wlr_src);
protocol!(Ext: ExtDataControlManagerV1, ExtDataControlDeviceV1 = ext_dev, ExtDataControlOfferV1 = ext_offer, ExtDataControlSourceV1 = ext_src);

/// A selection on its way in.
struct Reading {
    offer: Offer,
    /// The forms still to read, the next one last.
    left: Vec<String>,
    pipe: std::io::PipeReader,
    mime: String,
    buf: Vec<u8>,
    got: Vec<Format>,
    /// Bytes read so far, all forms.
    size: usize,
    until: Instant,
}

pub struct Watch {
    conn: Connection,
    queue: EventQueue<State>,
    qh: QueueHandle<State>,
    control: Control,
    fd: OwnedFd,
    st: State,
    reading: Option<Reading>,
}

impl Watch {
    /// Connects; `None` when the compositor has neither protocol.
    pub fn connect() -> Option<Watch> {
        let conn = Connection::connect_to_env().ok()?;
        let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
        let qh = queue.handle();
        let seat: WlSeat = globals.bind(&qh, 1..=1, ()).ok()?;
        let control = match globals.bind::<ExtDataControlManagerV1, _, _>(&qh, 1..=1, ()) {
            Ok(m) => {
                let d = m.get_data_device(&seat, &qh, ());
                Control::Ext(m, d)
            }
            Err(_) => {
                // Version 1 leaves the middle button's selection out.
                let m: ZwlrDataControlManagerV1 = globals.bind(&qh, 1..=1, ()).ok()?;
                let d = m.get_data_device(&seat, &qh, ());
                Control::Wlr(m, d)
            }
        };
        conn.flush().ok()?;
        let fd = conn.backend().poll_fd().try_clone_to_owned().ok()?;
        Some(Watch { conn, queue, qh, control, fd, st: State::default(), reading: None })
    }

    /// The connection, to poll.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// The pipe of what is being read, to poll.
    pub fn pipe(&self) -> Option<BorrowedFd<'_>> {
        self.reading.as_ref().map(|r| r.pipe.as_fd())
    }

    /// How long the program that copied may still take.
    pub fn wake_in(&self) -> Option<Duration> {
        self.reading.as_ref().map(|r| r.until.saturating_duration_since(Instant::now()))
    }

    /// The connection is readable. `Err` when it is lost.
    pub fn dispatch(&mut self) -> Result<Option<Copied>, ()> {
        if let Some(g) = self.queue.prepare_read() {
            if let Err(e) = g.read() {
                use lite_ui::wayland_client::backend::WaylandError::Io;
                if !matches!(&e, Io(io) if io.kind() == std::io::ErrorKind::WouldBlock) {
                    return Err(());
                }
            }
        }
        self.queue.dispatch_pending(&mut self.st).map_err(drop)?;
        let _ = self.conn.flush();
        if self.st.finished {
            return Err(());
        }
        if !std::mem::take(&mut self.st.changed) {
            return Ok(None);
        }
        self.reading = None;
        let Some(o) = self.st.selection.clone() else { return Ok(Some(Copied::Gone)) };
        let mimes = self.st.offers.iter().find(|(x, _)| *x == o).map(|(_, m)| m.as_slice()).unwrap_or(&[]);
        if secret(mimes) {
            return Ok(Some(Copied::Secret));
        }
        let Some(mut left) = wanted(mimes).filter(|_| !mimes.iter().any(|m| m == OWN)) else { return Ok(Some(Copied::Other)) };
        left.reverse();
        let started = self.next(o, left, Vec::new(), 0);
        Ok(Some(if started { Copied::Reading } else { Copied::Other }))
    }

    /// Asks for the next form of the selection.
    fn next(&mut self, offer: Offer, mut left: Vec<String>, got: Vec<Format>, size: usize) -> bool {
        let Some(mime) = left.pop() else { return false };
        let Ok((pipe, w)) = std::io::pipe() else { return false };
        offer.receive(mime.clone(), w.as_fd());
        drop(w);
        let _ = self.conn.flush();
        self.reading = Some(Reading { offer, left, pipe, mime, buf: Vec::new(), got, size, until: Instant::now() + PATIENCE });
        true
    }

    /// The pipe is readable, or it is time to give up. Every form of the item once
    /// all are here; `limit` is the most bytes an item may have. An item whose
    /// main form is larger is not kept, one with a too large side form is kept
    /// without it.
    pub fn read(&mut self, limit: usize) -> Option<Vec<Format>> {
        let r = self.reading.as_mut()?;
        let late = Instant::now() >= r.until;
        let mut chunk = [0u8; 65536];
        let n = if late { 0 } else { r.pipe.read(&mut chunk).unwrap_or(0) };
        r.buf.extend_from_slice(&chunk[..n]);
        r.size += n;
        let over = r.size > limit;
        if n > 0 && !over {
            return None;
        }
        let mut r = self.reading.take()?;
        if over || late || r.buf.is_empty() {
            r.size -= r.buf.len();
            if r.got.is_empty() {
                return None;
            }
        } else {
            r.got.push(Format { mime: r.mime, data: r.buf.into() });
        }
        if !late && !r.left.is_empty() && self.next(r.offer, r.left, r.got.clone(), r.size) {
            return None;
        }
        Some(r.got)
    }

    /// Makes `formats` the clipboard.
    pub fn set(&mut self, formats: Vec<Format>) {
        let mut mimes: Vec<&str> = Vec::new();
        for f in &formats {
            if TEXT.contains(&f.mime.as_str()) {
                mimes.extend(TEXT);
            } else {
                mimes.push(&f.mime);
            }
        }
        mimes.push(OWN);
        let old = self.st.source.take();
        let src = match &self.control {
            Control::Wlr(m, d) => {
                let s = m.create_data_source(&self.qh, ());
                mimes.iter().for_each(|x| s.offer(x.to_string()));
                d.set_selection(Some(&s));
                Source::Wlr(s)
            }
            Control::Ext(m, d) => {
                let s = m.create_data_source(&self.qh, ());
                mimes.iter().for_each(|x| s.offer(x.to_string()));
                d.set_selection(Some(&s));
                Source::Ext(s)
            }
        };
        self.st.source = Some((src, formats));
        if let Some((s, _)) = old {
            s.destroy();
        }
        let _ = self.conn.flush();
    }

    /// Lets go of the clipboard when it is ours: what it held is forgotten.
    pub fn unset(&mut self) {
        if let Some((s, _)) = self.st.source.take() {
            s.destroy();
            let _ = self.conn.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(m: &[&str]) -> Vec<String> {
        m.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn text_comes_before_pictures_and_files_stay_files() {
        assert_eq!(wanted(&v(&["image/png", "text/html", "text/plain"])), Some(v(&["text/plain", "text/html"])));
        assert_eq!(wanted(&v(&["text/html", "image/jpeg", "image/png"])), Some(v(&["image/png"])));
        assert_eq!(wanted(&v(&["text/uri-list", "UTF8_STRING", "STRING"])), Some(v(&["UTF8_STRING", "text/uri-list"])));
        assert_eq!(wanted(&v(&["text/uri-list"])), Some(v(&["text/uri-list"])));
        assert_eq!(wanted(&v(&["application/x-thing"])), None);
    }

    #[test]
    fn secrets_are_told_by_their_mark() {
        assert!(secret(&v(&["text/plain", "x-kde-passwordManagerHint"])));
        assert!(secret(&v(&["x-kde-passwordmanagerhint"])));
        assert!(!secret(&v(&["text/plain", "text/html"])));
    }

    #[test]
    fn any_name_of_text_gives_the_text() {
        let f = [Format { mime: "UTF8_STRING".into(), data: b"a".as_slice().into() }, Format { mime: "text/html".into(), data: b"<b>a</b>".as_slice().into() }];
        assert_eq!(data_for(&f, "text/plain").as_deref(), Some(b"a".as_slice()));
        assert_eq!(data_for(&f, "text/html").as_deref(), Some(b"<b>a</b>".as_slice()));
        assert_eq!(data_for(&f, "image/png"), None);
    }
}
