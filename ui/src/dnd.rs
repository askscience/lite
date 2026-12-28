//! Drag and drop of files between programs (`wl_data_device`).
//!
//! An app that takes files says so once ([`App::takes_drops`]); the runtime then
//! hands it where a drag is ([`App::drag_over`], whose answer tells the other
//! program whether a drop would do something there) and what was let go
//! ([`App::dropped`]). [`Cx::drag_files`] starts a drag out of a window.
//!
//! Nothing runs while no drag is on: the device is made only for the apps that use it.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::path::PathBuf;

use wayland_client::globals::GlobalList;
use wayland_client::protocol::{
    wl_data_device::{self, WlDataDevice},
    wl_data_device_manager::{DndAction, WlDataDeviceManager},
    wl_data_offer::{self, WlDataOffer},
    wl_data_source::{self, WlDataSource},
};
use wayland_client::{event_created_child, Connection, Dispatch, QueueHandle};

use crate::app::{App, Cx, Id, Runtime};

/// Largest thing taken from a drop.
const MAX: usize = 64 << 20;
const LIST: &str = "text/uri-list";
const PICTURES: [&str; 5] = ["image/png", "image/jpeg", "image/webp", "image/gif", "image/bmp"];

/// What was let go over a window.
#[derive(Clone, Debug, PartialEq)]
pub enum Dropped {
    /// Files of this machine.
    Files(Vec<PathBuf>),
    /// A picture with no file, as from a web page.
    Picture(Vec<u8>),
}

struct Offer {
    offer: WlDataOffer,
    mimes: Vec<String>,
}

struct Reading {
    pipe: std::io::PipeReader,
    data: Vec<u8>,
    mime: String,
    offer: Offer,
    id: Id,
    at: (f32, f32),
}

/// The drag part of the runtime's state.
#[derive(Default)]
pub struct Dnd {
    mgr: Option<WlDataDeviceManager>,
    dev: Option<WlDataDevice>,
    /// Offers named by the compositor, not in use yet.
    new: Vec<Offer>,
    /// The drag over one of our windows: the offer, the window, the place, the serial.
    over: Option<(Offer, Id, (f32, f32), u32, bool)>,
    reading: Option<Reading>,
    /// Our own drag and its files.
    source: Option<(WlDataSource, Vec<PathBuf>)>,
}

impl Dnd {
    /// The pipe of a drop being read, to poll.
    pub(crate) fn pipe(&self) -> Option<BorrowedFd<'_>> {
        self.reading.as_ref().map(|r| r.pipe.as_fd())
    }
}

/// The files of a `text/uri-list`; addresses of other machines are left out.
pub fn files(list: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for l in list.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
        let Some(rest) = l.strip_prefix("file:") else { continue };
        // file:///path, file:/path, file://host/path.
        let path = match rest.strip_prefix("//") {
            Some(p) => match p.find('/') {
                Some(0) => p,
                Some(n) if &p[..n] == "localhost" => &p[n..],
                _ => continue,
            },
            None => rest,
        };
        let (b, mut v, mut i) = (path.as_bytes(), Vec::with_capacity(path.len()), 0);
        while i < b.len() {
            match (b[i], path.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) {
                (b'%', Some(c)) => {
                    v.push(c);
                    i += 3;
                }
                (c, _) => {
                    v.push(c);
                    i += 1;
                }
            }
        }
        if v.first() == Some(&b'/') && !v.contains(&0) {
            use std::os::unix::ffi::OsStringExt;
            out.push(PathBuf::from(std::ffi::OsString::from_vec(v)));
        }
    }
    out
}

/// `files` as a `text/uri-list`.
pub fn list(files: &[PathBuf]) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::new();
    for f in files {
        s.push_str("file://");
        for b in f.as_os_str().as_bytes() {
            if b.is_ascii_alphanumeric() || b"/-_.~".contains(b) {
                s.push(*b as char);
            } else {
                s.push_str(&format!("%{b:02X}"));
            }
        }
        s.push_str("\r\n");
    }
    s
}

fn best<'a>(mimes: &'a [String]) -> Option<&'a str> {
    let has = |m: &str| mimes.iter().any(|x| x == m);
    has(LIST).then_some(LIST).or_else(|| PICTURES.into_iter().find(|m| has(m)))
}

impl<A: App> Cx<A> {
    pub(crate) fn bind_dnd(&mut self, globals: &GlobalList) {
        self.dnd.mgr = globals.bind(&self.qh, 1..=3, ()).ok();
    }

    /// Makes the device, once: without it the compositor tells us of no drag.
    pub(crate) fn watch_drags(&mut self) {
        if let (None, Some(m)) = (&self.dnd.dev, &self.dnd.mgr) {
            self.dnd.dev = Some(m.get_data_device(self.seat(), &self.qh, ()));
        }
    }

    /// Starts dragging `files` out of window `id`: to be called while the button
    /// pressed on it is held. False when the compositor has no drags.
    pub fn drag_files(&mut self, id: Id, files: Vec<PathBuf>) -> bool {
        self.watch_drags();
        let (Some(m), Some(d)) = (&self.dnd.mgr, &self.dnd.dev) else { return false };
        let Some(wl) = self.surface(id) else { return false };
        if files.is_empty() {
            return false;
        }
        let src = m.create_data_source(&self.qh, ());
        src.offer(LIST.into());
        if m_version(m) >= 3 {
            src.set_actions(DndAction::Copy | DndAction::Move);
        }
        d.start_drag(Some(&src), &wl, None, self.press_serial());
        if let Some((old, _)) = self.dnd.source.replace((src, files)) {
            old.destroy();
        }
        true
    }
}

fn m_version(m: &WlDataDeviceManager) -> u32 {
    use wayland_client::Proxy;
    m.version()
}

fn version(o: &WlDataOffer) -> u32 {
    use wayland_client::Proxy;
    o.version()
}

impl<A: App> Runtime<A> {
    /// Tells the other program whether a drop here does something, once it changes.
    fn answer_drag(&mut self, first: bool) {
        let Some((o, id, at, serial, was)) = self.cx.dnd.over.take() else { return };
        let mime = best(&o.mimes).map(str::to_string);
        let pictures = mime.as_deref().is_some_and(|m| m != LIST);
        let takes = mime.is_some() && self.with(|app, cx| app.drag_over(cx, id, Some(at), pictures)).unwrap_or(false);
        if first || takes != was {
            o.offer.accept(serial, mime.filter(|_| takes));
            if version(&o.offer) >= 3 {
                let a = if takes { DndAction::Copy } else { DndAction::None };
                o.offer.set_actions(a, a);
            }
        }
        self.cx.dnd.over = Some((o, id, at, serial, takes));
    }

    fn receive(&mut self, o: Offer, mime: String, id: Id, at: (f32, f32)) {
        let Ok((r, w)) = std::io::pipe() else { return o.offer.destroy() };
        o.offer.receive(mime.clone(), w.as_fd());
        self.cx.dnd.reading = Some(Reading { pipe: r, data: Vec::new(), mime, offer: o, id, at });
    }

    /// The pipe of a drop is readable.
    pub(crate) fn read_drop(&mut self) {
        let Some(r) = self.cx.dnd.reading.as_mut() else { return };
        let mut chunk = [0u8; 65536];
        // Readable: one read does not block.
        match r.pipe.read(&mut chunk) {
            Ok(n) if n > 0 && r.data.len() + n <= MAX => {
                r.data.extend_from_slice(&chunk[..n]);
                return;
            }
            _ => {}
        }
        let Some(r) = self.cx.dnd.reading.take() else { return };
        let what = if r.mime == LIST {
            Some(Dropped::Files(files(&String::from_utf8_lossy(&r.data)))).filter(|d| *d != Dropped::Files(Vec::new()))
        } else {
            Some(Dropped::Picture(r.data)).filter(|d| *d != Dropped::Picture(Vec::new()))
        };
        // An address with no file here, but the picture itself is on offer.
        if what.is_none() && r.mime == LIST {
            if let Some(m) = PICTURES.into_iter().find(|m| r.offer.mimes.iter().any(|x| x == m)) {
                return self.receive(r.offer, m.into(), r.id, r.at);
            }
        }
        if version(&r.offer.offer) >= 3 {
            r.offer.offer.finish();
        }
        r.offer.offer.destroy();
        if let Some(d) = what {
            self.with(|app, cx| app.dropped(cx, r.id, r.at, d));
        }
    }
}

impl<A: App> Dispatch<WlDataDeviceManager, ()> for Runtime<A> {
    fn event(_: &mut Self, _: &WlDataDeviceManager, _: <WlDataDeviceManager as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl<A: App> Dispatch<WlDataDevice, ()> for Runtime<A> {
    fn event(rt: &mut Self, _: &WlDataDevice, event: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_device::Event::DataOffer { id } => rt.cx.dnd.new.push(Offer { offer: id, mimes: Vec::new() }),
            // The clipboard has its own way ([`crate::clipboard`]).
            wl_data_device::Event::Selection { .. } => {
                for o in rt.cx.dnd.new.drain(..) {
                    o.offer.destroy();
                }
            }
            wl_data_device::Event::Enter { serial, surface, x, y, id } => {
                let Some(offer) = id else { return };
                let Some(k) = rt.cx.dnd.new.iter().position(|o| o.offer == offer) else { return };
                let o = rt.cx.dnd.new.remove(k);
                match rt.id_of(&surface) {
                    Some(id) => {
                        let at = rt.local(id, x, y);
                        rt.cx.dnd.over = Some((o, id, at, serial, false));
                        rt.answer_drag(true);
                    }
                    None => o.offer.destroy(),
                }
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                if let Some(id) = rt.cx.dnd.over.as_ref().map(|o| o.1) {
                    let at = rt.local(id, x, y);
                    if let Some(o) = &mut rt.cx.dnd.over {
                        o.2 = at;
                    }
                    rt.answer_drag(false);
                }
            }
            wl_data_device::Event::Leave => {
                if let Some((o, id, ..)) = rt.cx.dnd.over.take() {
                    o.offer.destroy();
                    rt.with(|app, cx| app.drag_over(cx, id, None, false));
                }
            }
            wl_data_device::Event::Drop => {
                let Some((o, id, at, _, takes)) = rt.cx.dnd.over.take() else { return };
                rt.with(|app, cx| app.drag_over(cx, id, None, false));
                match best(&o.mimes).map(str::to_string).filter(|_| takes) {
                    Some(m) => rt.receive(o, m, id, at),
                    None => o.offer.destroy(),
                }
            }
            _ => {}
        }
    }

    event_created_child!(Runtime<A>, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl<A: App> Dispatch<WlDataOffer, ()> for Runtime<A> {
    fn event(rt: &mut Self, offer: &WlDataOffer, event: wl_data_offer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            if let Some(o) = rt.cx.dnd.new.iter_mut().find(|o| &o.offer == offer) {
                o.mimes.push(mime_type);
            }
        }
    }
}

impl<A: App> Dispatch<WlDataSource, ()> for Runtime<A> {
    fn event(rt: &mut Self, src: &WlDataSource, event: wl_data_source::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if !rt.cx.dnd.source.as_ref().is_some_and(|s| &s.0 == src) {
            return;
        }
        match event {
            wl_data_source::Event::Send { fd, .. } => {
                if let Some((_, f)) = &rt.cx.dnd.source {
                    // Many files do not fit the pipe, and who receives may be slow.
                    let s = list(f);
                    std::thread::spawn(move || {
                        let _ = std::fs::File::from(fd).write_all(s.as_bytes());
                    });
                }
            }
            wl_data_source::Event::Cancelled | wl_data_source::Event::DndFinished => {
                if let Some((s, _)) = rt.cx.dnd.source.take() {
                    s.destroy();
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_addresses() {
        let l = "# from a program\r\nfile:///home/a/My%20file.odt\r\nfile://localhost/tmp/x\r\nfile://other/tmp/y\r\nhttps://example.org/a.png\r\nfile:/b%c3%a8\r\n";
        assert_eq!(files(l), ["/home/a/My file.odt", "/tmp/x", "/b\u{e8}"].map(PathBuf::from));
        let f = vec![PathBuf::from("/tmp/a b\u{e8}%.png")];
        assert_eq!(list(&f), "file:///tmp/a%20b%C3%A8%25.png\r\n");
        assert_eq!(files(&list(&f)), f);
        assert_eq!(best(&["text/html".into(), "image/png".into()]), Some("image/png"));
        assert_eq!(best(&["image/png".into(), LIST.into()]), Some(LIST));
        assert_eq!(best(&["text/plain".into()]), None);
    }
}
