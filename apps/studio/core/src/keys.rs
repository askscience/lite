//! MIDI keyboards, read from the kernel with no library: its sequencer
//! (`/dev/snd/seq`), which every program can listen to at the same time and
//! which says when a keyboard is plugged in; where there is none, the raw
//! devices (`/dev/snd/midiC*D*`).
//!
//! [`Keyboard::open`] starts a thread that sleeps until a key moves; dropped,
//! the thread ends. It is only there while a track is armed.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What a keyboard says. The pedal is worked out by [`Pedal`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Msg {
    On { key: u8, vel: u8 },
    Off { key: u8 },
    Control { number: u8, value: u8 },
}

pub struct Keyboard {
    quit: UnixStream,
    thread: Option<std::thread::JoinHandle<()>>,
    names: Arc<Mutex<Vec<String>>>,
}

impl Keyboard {
    /// Listens to every keyboard there is and those that come. `heard` runs
    /// on the thread that reads, as soon as a key moves.
    pub fn open(heard: impl FnMut(Msg) + Send + 'static) -> Keyboard {
        let (quit, far) = UnixStream::pair().expect("a socket pair");
        let names = Arc::new(Mutex::new(Vec::new()));
        let list = names.clone();
        let thread = std::thread::Builder::new().name("studio-keys".into()).spawn(move || listen(far, &list, heard)).ok();
        Keyboard { quit, thread, names }
    }

    /// The keyboards connected.
    pub fn names(&self) -> Vec<String> {
        self.names.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        let _ = self.quit.shutdown(std::net::Shutdown::Both);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn listen(quit: UnixStream, names: &Mutex<Vec<String>>, mut heard: impl FnMut(Msg)) {
    // Before the window, after the audio: a key must not wait.
    crate::rt::go_real_time(8);
    match Seq::open() {
        Ok(s) => s.listen(&quit, names, &mut heard),
        Err(_) => raw(&quit, names, &mut heard),
    }
}

/// Waits for one of `fds`; false when it is time to go.
fn wait(quit: &UnixStream, fds: &[i32], ms: i32) -> bool {
    let mut p: Vec<libc::pollfd> = std::iter::once(quit.as_raw_fd()).chain(fds.iter().copied()).map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }).collect();
    // SAFETY: a vector of our own descriptors.
    unsafe { libc::poll(p.as_mut_ptr(), p.len() as _, ms) };
    p[0].revents == 0
}

/* ── the kernel's sequencer ─────────────────────────────────── */

const CLIENT_ID: u32 = 0x8004_5301;
const GET_CLIENT: u32 = 0xc0bc_5310;
const SET_CLIENT: u32 = 0x40bc_5311;
const CREATE_PORT: u32 = 0xc0a8_5320;
const SUBSCRIBE: u32 = 0x4050_5330;
const NEXT_CLIENT: u32 = 0xc0bc_5351;
const NEXT_PORT: u32 = 0xc0a8_5352;

const CAP_WRITE: u32 = 1 << 1;
const CAP_SUBS_WRITE: u32 = 1 << 6;
/// A port that can be read, and by whoever asks.
const CAP_HEAR: u32 = 1 | 1 << 5;
const CAP_NO_EXPORT: u32 = 1 << 7;
/// The kernel's own: the one that says what comes and goes, and the one that
/// only repeats what it is sent.
const SYSTEM: u8 = 0;
const THROUGH: u8 = 14;

const EV_ON: u8 = 6;
const EV_OFF: u8 = 7;
const EV_CONTROL: u8 = 10;
const EV_COME_AND_GO: std::ops::RangeInclusive<u8> = 60..=65;

#[repr(C)]
struct Client {
    client: i32,
    kind: i32,
    name: [u8; 64],
    rest: [u8; 116],
}

#[repr(C)]
struct Port {
    addr: [u8; 2],
    name: [u8; 64],
    pad: [u8; 2],
    cap: u32,
    kind: u32,
    rest: [u8; 92],
}

#[repr(C)]
struct Subscribe {
    from: [u8; 2],
    to: [u8; 2],
    rest: [u8; 76],
}

/// `struct snd_seq_event`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Event {
    kind: u8,
    head: [u8; 11],
    from: [u8; 2],
    to: [u8; 2],
    data: [u8; 12],
}

const _: () = assert!(size_of::<Client>() == 188 && size_of::<Port>() == 168 && size_of::<Subscribe>() == 80 && size_of::<Event>() == 28);

struct Seq {
    fd: OwnedFd,
    me: u8,
    port: u8,
}

fn open(path: &str, flags: i32) -> io::Result<OwnedFd> {
    let p = CString::new(path).map_err(io::Error::other)?;
    // SAFETY: a plain open; the descriptor is ours alone.
    unsafe {
        let fd = libc::open(p.as_ptr(), flags | libc::O_NONBLOCK | libc::O_CLOEXEC);
        if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(OwnedFd::from_raw_fd(fd)) }
    }
}

fn name_of(b: &[u8]) -> String {
    String::from_utf8_lossy(b.split(|c| *c == 0).next().unwrap_or(&[])).trim().to_string()
}

impl Seq {
    fn ask<T>(&self, what: u32, v: &mut T) -> io::Result<()> {
        // SAFETY: each request goes with the structure of its size (checked
        // above against the kernel's).
        let r = unsafe { libc::ioctl(self.fd.as_raw_fd(), what as _, v as *mut T) };
        if r < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    fn client() -> Client {
        Client { client: 0, kind: 0, name: [0; 64], rest: [0; 116] }
    }

    fn port_info() -> Port {
        Port { addr: [0; 2], name: [0; 64], pad: [0; 2], cap: 0, kind: 0, rest: [0; 92] }
    }

    fn open() -> io::Result<Seq> {
        let mut s = Seq { fd: open("/dev/snd/seq", libc::O_RDWR)?, me: 0, port: 0 };
        let mut id = 0i32;
        s.ask(CLIENT_ID, &mut id)?;
        s.me = id as u8;
        let mut c = Seq::client();
        c.client = id;
        s.ask(GET_CLIENT, &mut c)?;
        c.name = [0; 64];
        c.name[..11].copy_from_slice(b"Lite Studio");
        s.ask(SET_CLIENT, &mut c)?;
        let mut p = Seq::port_info();
        p.addr[0] = s.me;
        p.name[..8].copy_from_slice(b"Keyboard");
        p.cap = CAP_WRITE | CAP_SUBS_WRITE;
        // Generic MIDI, an application.
        p.kind = 1 << 1 | 1 << 20;
        s.ask(CREATE_PORT, &mut p)?;
        s.port = p.addr[1];
        // Who comes and who goes.
        s.hear([SYSTEM, 1])?;
        Ok(s)
    }

    fn hear(&self, from: [u8; 2]) -> io::Result<()> {
        self.ask(SUBSCRIBE, &mut Subscribe { from, to: [self.me, self.port], rest: [0; 76] })
    }

    /// Connects every keyboard; one already connected stays so.
    fn connect(&self) -> Vec<String> {
        let mut names = Vec::new();
        let mut c = Seq::client();
        c.client = -1;
        while self.ask(NEXT_CLIENT, &mut c).is_ok() {
            let id = c.client as u8;
            if id == SYSTEM || id == THROUGH || id == self.me {
                continue;
            }
            let mut p = Seq::port_info();
            p.addr = [id, 255];
            let mut any = false;
            while self.ask(NEXT_PORT, &mut p).is_ok() {
                if p.cap & CAP_HEAR == CAP_HEAR && p.cap & CAP_NO_EXPORT == 0 {
                    any |= match self.hear(p.addr) {
                        Ok(()) => true,
                        Err(e) => e.raw_os_error() == Some(libc::EBUSY),
                    };
                }
            }
            if any {
                names.push(name_of(&c.name));
            }
        }
        names
    }

    fn listen(&self, quit: &UnixStream, names: &Mutex<Vec<String>>, heard: &mut impl FnMut(Msg)) {
        let set = || *names.lock().unwrap_or_else(|e| e.into_inner()) = self.connect();
        set();
        let mut evs = [Event { kind: 0, head: [0; 11], from: [0; 2], to: [0; 2], data: [0; 12] }; 32];
        while wait(quit, &[self.fd.as_raw_fd()], -1) {
            // SAFETY: the kernel writes whole events, at most as many as fit.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), evs.as_mut_ptr().cast(), size_of_val(&evs)) };
            if n < 0 {
                match io::Error::last_os_error().raw_os_error() {
                    Some(libc::EAGAIN | libc::EINTR | libc::ENOSPC) => continue,
                    _ => return,
                }
            }
            for e in &evs[..n as usize / size_of::<Event>()] {
                let d = &e.data;
                match e.kind {
                    EV_ON if d[2] > 0 => heard(Msg::On { key: d[1] & 127, vel: d[2] & 127 }),
                    EV_ON | EV_OFF => heard(Msg::Off { key: d[1] & 127 }),
                    EV_CONTROL => {
                        let word = |i: usize| u32::from_ne_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);
                        heard(Msg::Control { number: word(4).min(127) as u8, value: word(8).min(127) as u8 });
                    }
                    k if EV_COME_AND_GO.contains(&k) && e.from[0] == SYSTEM => set(),
                    _ => {}
                }
            }
        }
    }
}

/* ── the raw devices ────────────────────────────────────────── */

/// The bytes of a keyboard's cable, put together.
#[derive(Default)]
struct Wire {
    status: u8,
    data: [u8; 2],
    n: usize,
}

impl Wire {
    fn byte(&mut self, b: u8) -> Option<Msg> {
        match b {
            // Clock and the like, in the middle of anything.
            0xf8.. => return None,
            0x80.. => {
                (self.status, self.n) = (if b < 0xf0 { b } else { 0 }, 0);
                return None;
            }
            _ => {}
        }
        let need = match self.status & 0xf0 {
            0 => return None,
            0xc0 | 0xd0 => 1,
            _ => 2,
        };
        self.data[self.n] = b;
        self.n += 1;
        if self.n < need {
            return None;
        }
        self.n = 0;
        let [a, v] = self.data;
        match self.status & 0xf0 {
            0x90 if v > 0 => Some(Msg::On { key: a, vel: v }),
            0x80 | 0x90 => Some(Msg::Off { key: a }),
            0xb0 => Some(Msg::Control { number: a, value: v }),
            _ => None,
        }
    }
}

fn raw(quit: &UnixStream, names: &Mutex<Vec<String>>, heard: &mut impl FnMut(Msg)) {
    let mut open_now: Vec<(String, OwnedFd, Wire)> = Vec::new();
    loop {
        let there: Vec<String> = std::fs::read_dir("/dev/snd").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("midiC")).collect();
        for n in there {
            if !open_now.iter().any(|o| o.0 == n) {
                if let Ok(fd) = open(&format!("/dev/snd/{n}"), libc::O_RDONLY) {
                    open_now.push((n, fd, Wire::default()));
                }
            }
        }
        *names.lock().unwrap_or_else(|e| e.into_inner()) = open_now.iter().map(|o| card_name(&o.0)).collect();
        let fds: Vec<i32> = open_now.iter().map(|o| o.1.as_raw_fd()).collect();
        // Nothing says when one is plugged in: looked for now and then.
        if !wait(quit, &fds, Duration::from_secs(3).as_millis() as i32) {
            return;
        }
        open_now.retain_mut(|(_, fd, wire)| {
            let mut b = [0u8; 256];
            // SAFETY: a read into our own buffer.
            let n = unsafe { libc::read(fd.as_raw_fd(), b.as_mut_ptr().cast(), b.len()) };
            if n < 0 {
                return matches!(io::Error::last_os_error().raw_os_error(), Some(libc::EAGAIN | libc::EINTR));
            }
            b[..n as usize].iter().filter_map(|b| wire.byte(*b)).for_each(&mut *heard);
            n > 0
        });
    }
}

/// `midiC1D0` is on card 1: its name.
fn card_name(dev: &str) -> String {
    let card = dev.trim_start_matches("midiC").split('D').next().unwrap_or("0");
    std::fs::read_to_string(format!("/proc/asound/card{card}/id")).map(|s| s.trim().to_string()).unwrap_or_else(|_| dev.to_string())
}

/* ── the pedal ──────────────────────────────────────────────── */

/// Keys held, by a finger or by the sustain pedal.
pub struct Pedal {
    down: bool,
    kept: [bool; 128],
}

impl Default for Pedal {
    fn default() -> Pedal {
        Pedal { down: false, kept: [false; 128] }
    }
}

impl Pedal {
    /// What sounds after `m`: calls `f` with each key and its velocity, 0 when
    /// it ends.
    pub fn take(&mut self, m: Msg, mut f: impl FnMut(u8, u8)) {
        match m {
            Msg::On { key, vel } => {
                // Struck again under the pedal: the first one ends.
                if std::mem::take(&mut self.kept[key as usize]) {
                    f(key, 0);
                }
                f(key, vel);
            }
            Msg::Off { key } if self.down => self.kept[key as usize] = true,
            Msg::Off { key } => f(key, 0),
            Msg::Control { number: 64, value } => {
                self.down = value >= 64;
                if !self.down {
                    for (k, kept) in self.kept.iter_mut().enumerate() {
                        if std::mem::take(kept) {
                            f(k as u8, 0);
                        }
                    }
                }
            }
            // All sound off, all notes off.
            Msg::Control { number: 120 | 123, .. } => {
                *self = Pedal::default();
                (0..128).for_each(|k| f(k, 0));
            }
            Msg::Control { .. } => {}
        }
    }
}

/// Plays a keyboard that is not there, through the kernel's sequencer: for
/// tests, and for `lite-studio-core`'s `keys` example.
pub struct Pretend(Seq);

impl Pretend {
    pub fn new() -> io::Result<Pretend> {
        let mut s = Seq { fd: open("/dev/snd/seq", libc::O_RDWR)?, me: 0, port: 0 };
        let mut id = 0i32;
        s.ask(CLIENT_ID, &mut id)?;
        s.me = id as u8;
        let mut p = Seq::port_info();
        p.addr[0] = s.me;
        p.name[..7].copy_from_slice(b"Pretend");
        p.cap = CAP_HEAR;
        p.kind = 1 << 1;
        s.ask(CREATE_PORT, &mut p)?;
        s.port = p.addr[1];
        Ok(Pretend(s))
    }

    pub fn say(&self, m: Msg) -> io::Result<()> {
        // To whoever listens, now.
        let mut e = Event { kind: 0, head: [0; 11], from: [self.0.me, self.0.port], to: [254, 253], data: [0; 12] };
        e.head[2] = 253;
        match m {
            Msg::On { key, vel } => (e.kind, e.data[1], e.data[2]) = (EV_ON, key, vel),
            Msg::Off { key } => (e.kind, e.data[1]) = (EV_OFF, key),
            Msg::Control { number, value } => (e.kind, e.data[4], e.data[8]) = (EV_CONTROL, number, value),
        }
        // SAFETY: one whole event of ours.
        let n = unsafe { libc::write(self.0.fd.as_raw_fd(), (&raw const e).cast(), size_of::<Event>()) };
        if n < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn a_cable_says_keys_with_running_status() {
        let mut w = Wire::default();
        let m: Vec<Msg> = [0x90, 60, 100, 0xf8, 62, 90, 60, 0, 0xb0, 64, 127, 0xc0, 5, 0x80, 62, 10].iter().filter_map(|b| w.byte(*b)).collect();
        assert_eq!(m, [Msg::On { key: 60, vel: 100 }, Msg::On { key: 62, vel: 90 }, Msg::Off { key: 60 }, Msg::Control { number: 64, value: 127 }, Msg::Off { key: 62 }]);
    }

    #[test]
    fn the_pedal_keeps_the_keys() {
        let mut p = Pedal::default();
        let mut said = Vec::new();
        for m in [Msg::On { key: 60, vel: 80 }, Msg::Control { number: 64, value: 127 }, Msg::Off { key: 60 }, Msg::On { key: 60, vel: 70 }, Msg::Off { key: 60 }, Msg::Control { number: 64, value: 0 }, Msg::Off { key: 61 }] {
            p.take(m, |k, v| said.push((k, v)));
        }
        assert_eq!(said, [(60, 80), (60, 0), (60, 70), (60, 0), (61, 0)]);
    }

    /// With the kernel's sequencer: a keyboard there before and one plugged in
    /// later are both heard. Elsewhere there is nothing to try.
    #[test]
    fn keyboards_are_heard_even_when_plugged_in_later() {
        let Ok(first) = Pretend::new() else { return };
        let (tx, rx) = channel();
        let k = Keyboard::open(move |m| {
            let _ = tx.send(m);
        });
        let heard = |from: &Pretend, m: Msg| {
            for _ in 0..100 {
                from.say(m).unwrap();
                if let Ok(got) = rx.recv_timeout(Duration::from_millis(20)) {
                    while rx.try_recv().is_ok() {}
                    return got;
                }
            }
            panic!("not heard");
        };
        assert_eq!(heard(&first, Msg::On { key: 64, vel: 99 }), Msg::On { key: 64, vel: 99 });
        let later = Pretend::new().unwrap();
        assert_eq!(heard(&later, Msg::Control { number: 64, value: 127 }), Msg::Control { number: 64, value: 127 });
        assert!(k.names().len() >= 2, "{:?}", k.names());
    }
}
