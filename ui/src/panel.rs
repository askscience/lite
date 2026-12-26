//! A small screen with no compositor on it (the Touch Bar of a MacBook Pro), its touches and
//! single keys, straight from the kernel.
//!
//! - [`Panel`]: a DRM card with one screen. One dumb buffer, a mode set, and a `DIRTYFB` with
//!   the area that changed; [`crate::hosted::Hosted`] makes the pixels. A panel mounted on its
//!   side (60x2008) is turned: the caller always sees the long side as the width.
//! - [`Touches`]: the fingers of a digitizer (evdev), as fractions of its sides.
//! - [`KeyWatch`]: one key of a keyboard, held or not (Fn), which the compositor never tells.
//! - [`Keys`]: a keyboard with a few keys, for a strip that shows F1 to F12.
//!
//! Everything is a file descriptor for `App::fds`: no thread, no timer. Who may open them is
//! the business of udev rules.

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use memmap2::{MmapMut, MmapOptions};

extern "C" {
    // In the C library std already links; the crates that wrap it are no dependency of ours.
    fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
}

#[repr(C)]
#[derive(Default)]
struct CardRes {
    fb_ptr: u64,
    crtc_ptr: u64,
    connector_ptr: u64,
    encoder_ptr: u64,
    fbs: u32,
    crtcs: u32,
    connectors: u32,
    encoders: u32,
    size: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ModeInfo {
    clock: u32,
    hdisplay: u16,
    h: [u16; 4],
    vdisplay: u16,
    v: [u16; 4],
    vrefresh: u32,
    flags: u32,
    kind: u32,
    name: [u8; 32],
}

#[repr(C)]
#[derive(Default)]
struct GetConnector {
    encoders_ptr: u64,
    modes_ptr: u64,
    props_ptr: u64,
    prop_values_ptr: u64,
    modes: u32,
    props: u32,
    encoders: u32,
    encoder: u32,
    connector: u32,
    kind: u32,
    kind_id: u32,
    connection: u32,
    mm: [u32; 2],
    subpixel: u32,
    pad: u32,
}

#[repr(C)]
#[derive(Default)]
struct Crtc {
    connectors_ptr: u64,
    connectors: u32,
    crtc: u32,
    fb: u32,
    x: u32,
    y: u32,
    gamma: u32,
    mode_valid: u32,
    mode: ModeInfo,
}

#[repr(C)]
#[derive(Default)]
struct CreateDumb {
    height: u32,
    width: u32,
    bpp: u32,
    flags: u32,
    handle: u32,
    pitch: u32,
    size: u64,
}

#[repr(C)]
#[derive(Default)]
struct AddFb {
    fb: u32,
    width: u32,
    height: u32,
    pitch: u32,
    bpp: u32,
    depth: u32,
    handle: u32,
}

#[repr(C)]
#[derive(Default)]
struct MapDumb {
    handle: u32,
    pad: u32,
    offset: u64,
}

#[repr(C)]
#[derive(Default)]
struct Dirty {
    fb: u32,
    flags: u32,
    color: u32,
    clips: u32,
    clips_ptr: u64,
}

/// `_IOWR` of a type, and `_IO`.
const fn iowr<T>(group: u8, nr: u8) -> u32 {
    (3 << 30) | ((std::mem::size_of::<T>() as u32) << 16) | ((group as u32) << 8) | nr as u32
}
const SET_MASTER: u32 = ((b'd' as u32) << 8) | 0x1e;
const DROP_MASTER: u32 = ((b'd' as u32) << 8) | 0x1f;
const RESOURCES: u32 = iowr::<CardRes>(b'd', 0xA0);
const SET_CRTC: u32 = iowr::<Crtc>(b'd', 0xA2);
const CONNECTOR: u32 = iowr::<GetConnector>(b'd', 0xA7);
const ADD_FB: u32 = iowr::<AddFb>(b'd', 0xAE);
const DIRTY_FB: u32 = iowr::<Dirty>(b'd', 0xB1);
const CREATE_DUMB: u32 = iowr::<CreateDumb>(b'd', 0xB2);
const MAP_DUMB: u32 = iowr::<MapDumb>(b'd', 0xB3);

fn call<T>(f: &File, request: u32, arg: &mut T) -> io::Result<()> {
    loop {
        // SAFETY: every request here is made from the size of `T`, which the kernel fills.
        if unsafe { ioctl(f.as_raw_fd(), request as std::ffi::c_ulong, std::ptr::from_mut(arg)) } >= 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

fn plain(f: &File, request: u32) -> io::Result<()> {
    // SAFETY: a request without an argument.
    if unsafe { ioctl(f.as_raw_fd(), request as std::ffi::c_ulong, 0) } >= 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// The card made by one of `drivers` (`appletbdrm`), if this computer has it now.
pub fn find(drivers: &[&str]) -> Option<PathBuf> {
    let mut cards: Vec<PathBuf> = std::fs::read_dir("/sys/class/drm").ok()?.flatten().map(|e| e.path()).collect();
    cards.sort();
    cards.into_iter().find_map(|p| {
        let name = p.file_name()?.to_str()?;
        let digits = name.strip_prefix("card")?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let driver = std::fs::read_link(p.join("device/driver")).ok()?;
        drivers.contains(&driver.file_name()?.to_str()?).then(|| Path::new("/dev/dri").join(name))
    })
}

pub struct Panel {
    file: File,
    fb: u32,
    crtc: u32,
    connector: u32,
    mode: ModeInfo,
    map: MmapMut,
    pitch: usize,
    /// The panel's own size.
    native: (usize, usize),
    lit: bool,
}

impl Panel {
    /// Opens the card and makes a black buffer for its mode; [`Panel::light`] shows it.
    pub fn open(path: &Path) -> io::Result<Panel> {
        let none = |what: &str| io::Error::new(io::ErrorKind::NotFound, what.to_string());
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        let mut count = CardRes::default();
        call(&file, RESOURCES, &mut count)?;
        let (mut crtcs, mut connectors) = (vec![0u32; count.crtcs as usize], vec![0u32; count.connectors as usize]);
        let mut res = CardRes { crtc_ptr: crtcs.as_mut_ptr() as u64, connector_ptr: connectors.as_mut_ptr() as u64, crtcs: count.crtcs, connectors: count.connectors, ..CardRes::default() };
        call(&file, RESOURCES, &mut res)?;
        let crtc = *crtcs.first().ok_or_else(|| none("no CRTC"))?;
        let (connector, mode) = connectors
            .iter()
            .find_map(|&connector| {
                let mut ask = GetConnector { connector, ..GetConnector::default() };
                call(&file, CONNECTOR, &mut ask).ok().filter(|()| ask.modes > 0)?;
                let mut modes = vec![ModeInfo::default(); ask.modes as usize];
                let mut get = GetConnector { connector, modes_ptr: modes.as_mut_ptr() as u64, modes: ask.modes, ..GetConnector::default() };
                call(&file, CONNECTOR, &mut get).ok()?;
                Some((connector, modes[0]))
            })
            .ok_or_else(|| none("no mode"))?;
        let native = (mode.hdisplay as usize, mode.vdisplay as usize);
        let mut dumb = CreateDumb { width: native.0 as u32, height: native.1 as u32, bpp: 32, ..CreateDumb::default() };
        call(&file, CREATE_DUMB, &mut dumb)?;
        let mut fb = AddFb { width: dumb.width, height: dumb.height, pitch: dumb.pitch, bpp: 32, depth: 24, handle: dumb.handle, ..AddFb::default() };
        call(&file, ADD_FB, &mut fb)?;
        let mut at = MapDumb { handle: dumb.handle, ..MapDumb::default() };
        call(&file, MAP_DUMB, &mut at)?;
        // SAFETY: the buffer is ours alone, and lives as long as the file it is mapped from.
        let mut map = unsafe { MmapOptions::new().offset(at.offset).len(dumb.size as usize).map_mut(&file)? };
        map.fill(0);
        Ok(Panel { file, fb: fb.fb, crtc, connector, mode, map, pitch: dumb.pitch as usize, native, lit: false })
    }

    /// Its size in pixels, the long side first.
    pub fn size(&self) -> (u32, u32) {
        let (w, h) = (self.native.0 as u32, self.native.1 as u32);
        (w.max(h), w.min(h))
    }

    pub fn lit(&self) -> bool {
        self.lit
    }

    /// Takes the card and shows the buffer. An error while another program holds it.
    pub fn light(&mut self) -> io::Result<()> {
        // The first to open the card has it already.
        let _ = plain(&self.file, SET_MASTER);
        let mut connector = self.connector;
        let mut crtc = Crtc { connectors_ptr: std::ptr::from_mut(&mut connector) as u64, connectors: 1, crtc: self.crtc, fb: self.fb, mode_valid: 1, mode: self.mode, ..Crtc::default() };
        call(&self.file, SET_CRTC, &mut crtc)?;
        self.lit = true;
        Ok(())
    }

    /// Lets the card go, for another program.
    pub fn release(&mut self) {
        let _ = plain(&self.file, DROP_MASTER);
        self.lit = false;
    }

    /// Copies the area `(x, y, w, h)` of `data` (RGBA, `stride` bytes a row, as
    /// [`crate::hosted::Hosted::data`]) to the panel. An error: the card is gone, or another
    /// program took it ([`Panel::lit`] is then false).
    pub fn show(&mut self, data: &[u8], stride: usize, (x, y, w, h): (u32, u32, u32, u32)) -> io::Result<()> {
        let (lw, lh) = self.size();
        let (x1, y1) = ((x + w).min(lw), (y + h).min(lh));
        if x >= x1 || y >= y1 {
            return Ok(());
        }
        let turned = self.native.1 > self.native.0;
        for ly in y as usize..y1 as usize {
            let row = &data[ly * stride..];
            for lx in x as usize..x1 as usize {
                // A quarter turn: the top of what is seen is the right side of the panel.
                let at = if turned { lx * self.pitch + (self.native.0 - 1 - ly) * 4 } else { ly * self.pitch + lx * 4 };
                let p = &row[lx * 4..lx * 4 + 4];
                self.map[at..at + 4].copy_from_slice(&[p[2], p[1], p[0], 255]);
            }
        }
        let area = area((x, y, x1, y1), self.native, turned);
        let mut dirty = Dirty { fb: self.fb, clips: 1, clips_ptr: area.as_ptr() as u64, ..Dirty::default() };
        call(&self.file, DIRTY_FB, &mut dirty).inspect_err(|_| self.lit = false)
    }
}

/// An area of the turned picture `(x0, y0, x1, y1)` in the panel's own pixels.
fn area((x0, y0, x1, y1): (u32, u32, u32, u32), native: (usize, usize), turned: bool) -> [u16; 4] {
    let n = native.0 as u32;
    if turned { [n - y1, x0, n - y0, x1] } else { [x0, y0, x1, y1] }.map(|v| v as u16)
}

// ---------- input ----------

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const BTN_TOUCH: u16 = 0x14a;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_X: u16 = 0x35;
const ABS_MT_Y: u16 = 0x36;
const ABS_MT_ID: u16 = 0x39;
/// The Fn key of a MacBook.
pub const KEY_FN: u16 = 0x1d0;

/// The devices (`/dev/input/event*`) whose name passes `wanted`.
pub fn devices(wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    names(&std::fs::read_to_string("/proc/bus/input/devices").unwrap_or_default(), wanted)
}

fn names(list: &str, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    list.split("\n\n")
        .filter_map(|block| {
            let name = block.lines().find_map(|l| l.strip_prefix("N: Name="))?.trim_matches('"');
            let event = block.lines().find_map(|l| l.strip_prefix("H: Handlers="))?.split_whitespace().find(|h| h.starts_with("event"))?;
            wanted(name).then(|| Path::new("/dev/input").join(event))
        })
        .collect()
}

struct Events {
    file: File,
}

impl Events {
    fn open(path: &Path) -> io::Result<Events> {
        const NONBLOCK: i32 = 0o4000;
        Ok(Events { file: OpenOptions::new().read(true).custom_flags(NONBLOCK).open(path)? })
    }

    /// The events waiting: type, code, value. An error when the device is gone.
    fn drain(&mut self, mut each: impl FnMut(u16, u16, i32)) -> io::Result<()> {
        // A `timeval`, two u16 and an i32.
        const SIZE: usize = std::mem::size_of::<usize>() * 2 + 8;
        let mut buf = [0u8; SIZE * 32];
        loop {
            match self.file.read(&mut buf) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    for e in buf[..n].chunks_exact(SIZE) {
                        let e = &e[SIZE - 8..];
                        each(u16::from_ne_bytes([e[0], e[1]]), u16::from_ne_bytes([e[2], e[3]]), i32::from_ne_bytes([e[4], e[5], e[6], e[7]]));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// The range of an axis, when the device has it.
    fn range(&self, axis: u16) -> Option<(i32, i32)> {
        // struct input_absinfo: value, minimum, maximum, fuzz, flat, resolution.
        let mut info = [0i32; 6];
        let request = (2 << 30) | (24 << 16) | (u32::from(b'E') << 8) | (0x40 + u32::from(axis));
        call(&self.file, request, &mut info).ok().filter(|()| info[2] > info[1]).map(|()| (info[1], info[2]))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
}

/// A finger, where it is as a fraction of the digitizer's sides.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Touch {
    pub finger: usize,
    pub phase: Phase,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Default)]
struct Contact {
    down: bool,
    told: bool,
    moved: bool,
    x: i32,
    y: i32,
}

/// The fingers from the kernel's events: slots, or a device that knows one finger only.
struct Decoder {
    x: (i32, i32),
    y: (i32, i32),
    many: bool,
    slot: usize,
    contacts: [Contact; 10],
}

impl Decoder {
    fn event(&mut self, kind: u16, code: u16, value: i32, out: &mut Vec<Touch>) {
        let slot = self.slot;
        let c = &mut self.contacts[slot];
        match (kind, code, self.many) {
            (EV_ABS, ABS_MT_SLOT, true) => self.slot = (value.max(0) as usize).min(9),
            (EV_ABS, ABS_MT_ID, true) => c.down = value >= 0,
            (EV_KEY, BTN_TOUCH, false) => c.down = value != 0,
            (EV_ABS, ABS_MT_X, true) | (EV_ABS, ABS_X, false) => (c.x, c.moved) = (value, true),
            (EV_ABS, ABS_MT_Y, true) | (EV_ABS, ABS_Y, false) => (c.y, c.moved) = (value, true),
            (EV_SYN, 0, _) => self.frame(out),
            _ => {}
        }
    }

    fn frame(&mut self, out: &mut Vec<Touch>) {
        let part = |v: i32, (min, max): (i32, i32)| ((v - min) as f32 / (max - min).max(1) as f32).clamp(0.0, 1.0);
        for (finger, c) in self.contacts.iter_mut().enumerate() {
            let phase = match (c.down, c.told) {
                (true, false) => Some(Phase::Down),
                (false, true) => Some(Phase::Up),
                (true, true) if c.moved => Some(Phase::Move),
                _ => None,
            };
            (c.told, c.moved) = (c.down, false);
            if let Some(phase) = phase {
                out.push(Touch { finger, phase, x: part(c.x, self.x), y: part(c.y, self.y) });
            }
        }
    }
}

pub struct Touches {
    events: Events,
    decoder: Decoder,
}

impl Touches {
    pub fn open(path: &Path) -> io::Result<Touches> {
        let events = Events::open(path)?;
        let pair = |a, b| events.range(a).zip(events.range(b));
        let many = pair(ABS_MT_X, ABS_MT_Y);
        let (x, y) = many.or_else(|| pair(ABS_X, ABS_Y)).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no position axes"))?;
        Ok(Touches { events, decoder: Decoder { x, y, many: many.is_some(), slot: 0, contacts: Default::default() } })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.events.file.as_fd()
    }

    /// What the fingers did since the last call; the moves of one between two frames are
    /// already one.
    pub fn read(&mut self) -> io::Result<Vec<Touch>> {
        let mut out = Vec::new();
        let d = &mut self.decoder;
        self.events.drain(|t, c, v| d.event(t, c, v, &mut out))?;
        Ok(out)
    }
}

/// Whether one key of a keyboard is held.
pub struct KeyWatch {
    events: Events,
    code: u16,
    held: bool,
}

impl KeyWatch {
    pub fn open(path: &Path, code: u16) -> io::Result<KeyWatch> {
        Ok(KeyWatch { events: Events::open(path)?, code, held: false })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.events.file.as_fd()
    }

    /// Reads what is waiting; the key's state when it changed.
    pub fn read(&mut self) -> io::Result<Option<bool>> {
        let (code, mut held) = (self.code, self.held);
        self.events.drain(|t, c, v| {
            if t == EV_KEY && c == code {
                held = v != 0;
            }
        })?;
        let changed = held != self.held;
        self.held = held;
        Ok(changed.then_some(held))
    }
}

/// F1 to F12, as the kernel numbers them.
pub const F_KEYS: [u16; 12] = [59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88];

#[repr(C)]
struct Setup {
    id: [u16; 4],
    name: [u8; 80],
    ff: u32,
}

const fn ui_io(nr: u8, size: usize) -> u32 {
    (((size > 0) as u32) << 30) | ((size as u32) << 16) | ((b'U' as u32) << 8) | nr as u32
}

/// A keyboard of ours with a few keys (`uinput`), like any other for the compositor.
pub struct Keys {
    file: File,
}

impl Keys {
    pub fn new(name: &str, keys: &[u16]) -> io::Result<Keys> {
        let file = OpenOptions::new().write(true).open("/dev/uinput")?;
        let set = |nr: u8, v: u16| {
            // SAFETY: both requests take a number, not a pointer.
            if unsafe { ioctl(file.as_raw_fd(), ui_io(nr, 4) as std::ffi::c_ulong, i32::from(v)) } < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
        };
        set(100, EV_KEY)?;
        for k in keys {
            set(101, *k)?;
        }
        let mut setup = Setup { id: [0x06, 0, 0, 1], name: [0; 80], ff: 0 };
        for (to, from) in setup.name.iter_mut().zip(name.bytes().take(79)) {
            *to = from;
        }
        call(&file, ui_io(3, std::mem::size_of::<Setup>()), &mut setup)?;
        plain(&file, ui_io(1, 0))?;
        Ok(Keys { file })
    }

    /// Presses a key and lets it go.
    pub fn tap(&mut self, key: u16) -> io::Result<()> {
        use std::io::Write;
        for (kind, code, value) in [(EV_KEY, key, 1i32), (EV_SYN, 0, 0), (EV_KEY, key, 0), (EV_SYN, 0, 0)] {
            let mut e = vec![0u8; std::mem::size_of::<usize>() * 2];
            e.extend(kind.to_ne_bytes());
            e.extend(code.to_ne_bytes());
            e.extend(value.to_ne_bytes());
            self.file.write_all(&e)?;
        }
        Ok(())
    }
}

/// Waits for any of `fds`: which have something to read, or are gone.
pub fn wait(fds: &[BorrowedFd]) -> Vec<bool> {
    use rustix::event::{poll, PollFd, PollFlags};
    let mut polled: Vec<PollFd> = fds.iter().map(|f| PollFd::new(f, PollFlags::IN)).collect();
    let _ = poll(&mut polled, -1);
    polled.iter().map(|p| !p.revents().is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_match_the_kernel_headers() {
        // From drm.h; the sizes are the structures'.
        assert_eq!([RESOURCES, SET_CRTC, CONNECTOR, ADD_FB], [0xC040_64A0, 0xC068_64A2, 0xC050_64A7, 0xC01C_64AE]);
        assert_eq!([DIRTY_FB, CREATE_DUMB, MAP_DUMB, SET_MASTER], [0xC018_64B1, 0xC020_64B2, 0xC010_64B3, 0x641e]);
        assert_eq!(std::mem::size_of::<ModeInfo>(), 68);
        // uinput.h
        assert_eq!([ui_io(100, 4), ui_io(101, 4), ui_io(3, std::mem::size_of::<Setup>()), ui_io(1, 0)], [0x4004_5564, 0x4004_5565, 0x405c_5503, 0x5501]);
    }

    #[test]
    fn a_turned_area() {
        // The left end of the strip, its upper half: the first rows of the panel, right half.
        assert_eq!(area((0, 0, 100, 30), (60, 2008), true), [30, 0, 60, 100]);
        assert_eq!(area((5, 6, 7, 8), (2008, 60), false), [5, 6, 7, 8]);
    }

    #[test]
    fn fingers() {
        let mut d = Decoder { x: (0, 1000), y: (0, 10), many: true, slot: 0, contacts: Default::default() };
        let mut out = Vec::new();
        for (t, c, v) in [(EV_ABS, ABS_MT_ID, 7), (EV_ABS, ABS_MT_X, 250), (EV_ABS, ABS_MT_Y, 5), (EV_SYN, 0, 0), (EV_ABS, ABS_MT_X, 500), (EV_SYN, 0, 0), (EV_SYN, 0, 0), (EV_ABS, ABS_MT_ID, -1), (EV_SYN, 0, 0)] {
            d.event(t, c, v, &mut out);
        }
        let seen: Vec<_> = out.iter().map(|t| (t.phase, t.x)).collect();
        assert_eq!(seen, [(Phase::Down, 0.25), (Phase::Move, 0.5), (Phase::Up, 0.5)]);
    }

    #[test]
    fn devices_by_name() {
        let list = "I: Bus=0003\nN: Name=\"Apple Inc. Touch Bar Display Touchpad\"\nH: Handlers=mouse2 event9 \n\nN: Name=\"Lid Switch\"\nH: Handlers=event0 \n";
        assert_eq!(names(list, |n| n.contains("Touch Bar")), [PathBuf::from("/dev/input/event9")]);
    }
}
