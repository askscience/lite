//! ALSA through the kernel's own interface: `/dev/snd/pcmC<card>D<device>p`
//! driven with the PCM ioctls, the way alsa-lib's `hw` plugin does it.
//!
//! No libasound is linked or loaded, so a static musl binary plays sound.
//! What alsa-lib would add on top (`plug` conversions, `dmix` mixing) is not
//! here: the sink asks the card for 16-bit (or 32-bit) stereo at the track's
//! rate, and the engine resamples when the card refuses that rate. One
//! program has the device at a time; when it is busy (a sound server holds
//! it), `open` fails with `Busy` and the engine falls back to a pipe sink.
//!
//! The structures follow `include/uapi/sound/asound.h` for 64-bit Linux
//! (x86-64, aarch64); the sizes are checked by the tests.

use std::ffi::CString;
use std::io;

use super::{Format, OpenError, SampleFormat, Sink};

const MASK_ACCESS: usize = 0;
const MASK_FORMAT: usize = 1;
const MASK_SUBFORMAT: usize = 2;
const IV_SAMPLE_BITS: usize = 8;
const IV_CHANNELS: usize = 10;
const IV_RATE: usize = 11;
const IV_PERIOD_SIZE: usize = 13;
const IV_BUFFER_SIZE: usize = 17;
const IV_FIRST: usize = 8;

const ACCESS_RW_INTERLEAVED: u32 = 3;
const FORMAT_S16_LE: u32 = 2;
const FORMAT_S32_LE: u32 = 10;
const SUBFORMAT_STD: u32 = 0;
const INFO_PAUSE: u32 = 0x0008_0000;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Interval {
    min: u32,
    max: u32,
    /// openmin:1, openmax:1, integer:1, empty:1
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Mask {
    bits: [u32; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct HwParams {
    flags: u32,
    masks: [Mask; 3],
    mres: [Mask; 5],
    intervals: [Interval; 12],
    ires: [Interval; 9],
    rmask: u32,
    cmask: u32,
    info: u32,
    msbits: u32,
    rate_num: u32,
    rate_den: u32,
    fifo_size: libc::c_ulong,
    reserved: [u8; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SwParams {
    tstamp_mode: i32,
    period_step: u32,
    sleep_min: u32,
    avail_min: libc::c_ulong,
    xfer_align: libc::c_ulong,
    start_threshold: libc::c_ulong,
    stop_threshold: libc::c_ulong,
    silence_threshold: libc::c_ulong,
    silence_size: libc::c_ulong,
    boundary: libc::c_ulong,
    proto: u32,
    tstamp_type: u32,
    reserved: [u8; 56],
}

#[repr(C)]
struct XferI {
    result: libc::c_long,
    buf: *const libc::c_void,
    frames: libc::c_ulong,
}

const fn ioc(dir: u32, nr: u32, size: usize) -> libc::c_ulong {
    ((dir << 30) | ((size as u32) << 16) | ((b'A' as u32) << 8) | nr) as libc::c_ulong
}
const NONE: u32 = 0;
const W: u32 = 1;
const R: u32 = 2;
const PVERSION: libc::c_ulong = ioc(R, 0x00, 4);
const HW_REFINE: libc::c_ulong = ioc(R | W, 0x10, std::mem::size_of::<HwParams>());
const HW_PARAMS: libc::c_ulong = ioc(R | W, 0x11, std::mem::size_of::<HwParams>());
const SW_PARAMS: libc::c_ulong = ioc(R | W, 0x13, std::mem::size_of::<SwParams>());
const DELAY: libc::c_ulong = ioc(R, 0x21, 8);
const PREPARE: libc::c_ulong = ioc(NONE, 0x40, 0);
const DROP: libc::c_ulong = ioc(NONE, 0x43, 0);
const DRAIN: libc::c_ulong = ioc(NONE, 0x44, 0);
const PAUSE: libc::c_ulong = ioc(W, 0x45, 4);
const RESUME: libc::c_ulong = ioc(NONE, 0x47, 0);
const WRITEI: libc::c_ulong = ioc(W, 0x50, std::mem::size_of::<XferI>());

impl HwParams {
    /// Every configuration allowed (alsa-lib's `snd_pcm_hw_params_any`).
    fn any() -> HwParams {
        let mut p = HwParams {
            flags: 0,
            masks: [Mask { bits: [u32::MAX; 8] }; 3],
            mres: [Mask::default(); 5],
            intervals: [Interval { min: 0, max: u32::MAX, flags: 0 }; 12],
            ires: [Interval::default(); 9],
            rmask: u32::MAX,
            cmask: 0,
            info: u32::MAX,
            msbits: 0,
            rate_num: 0,
            rate_den: 0,
            fifo_size: 0,
            reserved: [0; 64],
        };
        for m in &mut p.mres {
            m.bits = [0; 8];
        }
        p
    }

    fn set_mask(&mut self, which: usize, bit: u32) {
        let mut m = Mask::default();
        m.bits[(bit / 32) as usize] = 1 << (bit % 32);
        self.masks[which] = m;
        self.rmask |= 1 << which;
    }

    fn mask_has(&self, which: usize, bit: u32) -> bool {
        self.masks[which].bits[(bit / 32) as usize] & (1 << (bit % 32)) != 0
    }

    fn iv(&self, which: usize) -> Interval {
        self.intervals[which - IV_FIRST]
    }

    /// Limits an interval to `[min, max]`, integer values.
    fn set_iv(&mut self, which: usize, min: u32, max: u32) {
        let iv = &mut self.intervals[which - IV_FIRST];
        iv.min = min;
        iv.max = max;
        iv.flags = 0b100;
        self.rmask |= 1 << which;
    }
}

fn ioctl<T>(fd: i32, req: libc::c_ulong, arg: *mut T) -> io::Result<()> {
    // SAFETY: `arg` points to a structure of the size encoded in `req`.
    let r = unsafe { libc::ioctl(fd, req as _, arg) };
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn ioctl0(fd: i32, req: libc::c_ulong) -> io::Result<()> {
    // SAFETY: an ioctl without argument.
    let r = unsafe { libc::ioctl(fd, req as _, 0) };
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// A playback device: card and device numbers (`hw:0,0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Device {
    pub card: u32,
    pub device: u32,
}

impl Device {
    /// `hw:C,D`, `hw:C`, `C,D` or `C`.
    pub fn parse(s: &str) -> Option<Device> {
        let s = s.trim();
        let s = s.strip_prefix("plughw:").or_else(|| s.strip_prefix("hw:")).unwrap_or(s);
        let mut it = s.split(',');
        let card = it.next()?.trim().parse().ok()?;
        let device = it.next().map(|d| d.trim().parse().ok()).unwrap_or(Some(0))?;
        Some(Device { card, device })
    }

    pub fn path(&self) -> String {
        format!("/dev/snd/pcmC{}D{}p", self.card, self.device)
    }

    /// The first playback device of the first card that has one, preferring
    /// analog outputs (device 0) to HDMI ones.
    pub fn first() -> Option<Device> {
        let mut found: Vec<Device> = std::fs::read_dir("/dev/snd")
            .ok()?
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                let rest = n.strip_prefix("pcmC")?.strip_suffix('p')?;
                let (c, d) = rest.split_once('D')?;
                Some(Device { card: c.parse().ok()?, device: d.parse().ok()? })
            })
            .collect();
        found.sort_by_key(|d| (d.card, d.device));
        found.into_iter().next()
    }
}

pub struct Alsa {
    fd: i32,
    fmt: Format,
    sample: SampleFormat,
    can_pause: bool,
    paused: bool,
    /// 32-bit output: the 16-bit samples widened here.
    wide: Vec<i32>,
    period: u32,
    buffer: u32,
}

impl Drop for Alsa {
    fn drop(&mut self) {
        let _ = ioctl0(self.fd, DROP);
        // SAFETY: the descriptor is ours.
        unsafe { libc::close(self.fd) };
    }
}

impl Alsa {
    /// Opens `dev` for `rate` Hz stereo with a buffer of about `buffer_ms`
    /// cut in four periods. The rate given back may differ (the nearest the
    /// card takes).
    pub fn open(dev: Device, rate: u32, buffer_ms: u32) -> Result<Alsa, OpenError> {
        let path = CString::new(dev.path()).unwrap();
        // Non-blocking open: a busy device answers EBUSY instead of waiting.
        // SAFETY: a plain open of a path we built.
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if fd < 0 {
            let e = io::Error::last_os_error();
            return Err(match e.raw_os_error() {
                Some(libc::EBUSY) => OpenError::Busy,
                Some(libc::ENOENT) | Some(libc::ENODEV) | Some(libc::ENXIO) => OpenError::NoDevice,
                _ => OpenError::Other(format!("{}: {e}", dev.path())),
            });
        }
        // Blocking writes from here on.
        // SAFETY: fcntl on our descriptor.
        unsafe {
            let fl = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, fl & !libc::O_NONBLOCK);
        }
        let close = |e: String| {
            // SAFETY: our descriptor.
            unsafe { libc::close(fd) };
            OpenError::Other(e)
        };
        let mut version: i32 = 0;
        ioctl(fd, PVERSION, &mut version).map_err(|e| close(format!("version: {e}")))?;

        // Access, then the sample format, then the rate.
        let mut base = HwParams::any();
        base.set_mask(MASK_ACCESS, ACCESS_RW_INTERLEAVED);
        base.set_mask(MASK_SUBFORMAT, SUBFORMAT_STD);
        base.set_iv(IV_CHANNELS, 2, 2);
        let mut p = base;
        ioctl(fd, HW_REFINE, &mut p).map_err(|e| close(format!("stereo interleaved: {e}")))?;
        let sample = if p.mask_has(MASK_FORMAT, FORMAT_S16_LE) {
            SampleFormat::S16
        } else if p.mask_has(MASK_FORMAT, FORMAT_S32_LE) {
            SampleFormat::S32
        } else {
            return Err(close("no 16 or 32-bit format".into()));
        };
        base.set_mask(MASK_FORMAT, if sample == SampleFormat::S16 { FORMAT_S16_LE } else { FORMAT_S32_LE });
        let range = p.iv(IV_RATE);
        let mut chosen = None;
        for r in [rate, 48_000, 44_100, 96_000, 88_200, 32_000] {
            if r < range.min || r > range.max {
                continue;
            }
            let mut q = base;
            q.set_iv(IV_RATE, r, r);
            if ioctl(fd, HW_REFINE, &mut q).is_ok() {
                chosen = Some((r, q));
                break;
            }
        }
        let (rate, mut p) = chosen.ok_or_else(|| close(format!("no usable rate in {}..{}", range.min, range.max)))?;

        // Buffer and period: at most `buffer_ms`, in periods of a quarter to
        // an eighth of it. Ranges, not values: cards want multiples of their
        // own; the kernel then takes the smallest period and largest buffer.
        let want = (rate as u64 * buffer_ms as u64 / 1000) as u32;
        for (bmin, pmin, pmax) in [(want / 2, want / 5, want / 3), (want / 2, want / 8, want / 4), (want / 4, 0, want / 2), (0, 0, u32::MAX)] {
            let mut q = p;
            q.set_iv(IV_BUFFER_SIZE, bmin, want.max(1));
            q.set_iv(IV_PERIOD_SIZE, pmin, pmax);
            if ioctl(fd, HW_REFINE, &mut q).is_ok() {
                p = q;
                break;
            }
        }
        ioctl(fd, HW_PARAMS, &mut p).map_err(|e| close(format!("hw params: {e}")))?;
        let period = p.iv(IV_PERIOD_SIZE).min.max(1);
        let buffer = p.iv(IV_BUFFER_SIZE).min.max(period);
        let bits = p.iv(IV_SAMPLE_BITS).min;
        if (sample == SampleFormat::S16 && bits != 16) || (sample == SampleFormat::S32 && bits != 32) {
            return Err(close(format!("unexpected sample width {bits}")));
        }

        let mut sw = SwParams {
            tstamp_mode: 0,
            period_step: 1,
            sleep_min: 0,
            avail_min: period as _,
            xfer_align: 1,
            // Start once half the buffer is there; stop (an underrun) when it runs dry.
            start_threshold: (buffer / 2).max(period) as _,
            stop_threshold: buffer as _,
            silence_threshold: 0,
            silence_size: 0,
            boundary: 0,
            proto: version as u32,
            tstamp_type: 0,
            reserved: [0; 56],
        };
        ioctl(fd, SW_PARAMS, &mut sw).map_err(|e| close(format!("sw params: {e}")))?;
        ioctl0(fd, PREPARE).map_err(|e| close(format!("prepare: {e}")))?;
        Ok(Alsa {
            fd,
            fmt: Format { rate, channels: 2 },
            sample,
            can_pause: p.info & INFO_PAUSE != 0,
            paused: false,
            wide: Vec::new(),
            period,
            buffer,
        })
    }

    pub fn period(&self) -> u32 {
        self.period
    }

    pub fn buffer(&self) -> u32 {
        self.buffer
    }

    /// After an underrun or a suspend: ready to write again.
    fn recover(&mut self, e: &io::Error) -> io::Result<()> {
        match e.raw_os_error() {
            Some(libc::EPIPE) => ioctl0(self.fd, PREPARE),
            Some(libc::ESTRPIPE) => {
                for _ in 0..50 {
                    match ioctl0(self.fd, RESUME) {
                        Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => std::thread::sleep(std::time::Duration::from_millis(20)),
                        Ok(()) => return Ok(()),
                        Err(_) => break,
                    }
                }
                ioctl0(self.fd, PREPARE)
            }
            _ => Err(io::Error::new(e.kind(), e.to_string())),
        }
    }
}

impl Sink for Alsa {
    fn format(&self) -> Format {
        self.fmt
    }

    fn write(&mut self, samples: &[i16]) -> io::Result<()> {
        if self.paused {
            self.pause(false)?;
        }
        let frames = samples.len() / 2;
        let mut done = 0usize;
        if self.sample == SampleFormat::S32 {
            self.wide.clear();
            self.wide.extend(samples.iter().map(|&s| (s as i32) << 16));
        }
        while done < frames {
            let ptr = match self.sample {
                SampleFormat::S16 => samples[done * 2..].as_ptr() as *const libc::c_void,
                SampleFormat::S32 => self.wide[done * 2..].as_ptr() as *const libc::c_void,
            };
            let mut x = XferI { result: 0, buf: ptr, frames: (frames - done) as _ };
            match ioctl(self.fd, WRITEI, &mut x) {
                Ok(()) => done += x.result.max(0) as usize,
                Err(e) if e.raw_os_error() == Some(libc::EINTR) || e.raw_os_error() == Some(libc::EAGAIN) => {}
                Err(e) => self.recover(&e)?,
            }
        }
        Ok(())
    }

    fn delay(&mut self) -> u64 {
        let mut d: i64 = 0;
        match ioctl(self.fd, DELAY, &mut d) {
            Ok(()) => d.max(0) as u64,
            Err(_) => 0,
        }
    }

    fn pause(&mut self, on: bool) -> io::Result<bool> {
        if on == self.paused {
            return Ok(true);
        }
        if !self.can_pause {
            if on {
                // No hardware pause: what is buffered is dropped and the
                // engine starts again from the position heard.
                ioctl0(self.fd, DROP)?;
                ioctl0(self.fd, PREPARE)?;
            }
            return Ok(false);
        }
        let mut v: i32 = on as i32;
        match ioctl(self.fd, PAUSE, &mut v) {
            Ok(()) => {
                self.paused = on;
                Ok(true)
            }
            // Not running yet (still filling): nothing to pause.
            Err(e) if e.raw_os_error() == Some(libc::EBADFD) => Ok(true),
            Err(e) => Err(e),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.paused = false;
        ioctl0(self.fd, DROP)?;
        ioctl0(self.fd, PREPARE)
    }

    fn drain(&mut self) -> io::Result<()> {
        if self.paused {
            self.pause(false)?;
        }
        match ioctl0(self.fd, DRAIN) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(libc::EPIPE) => {}
            Err(e) => return Err(e),
        }
        ioctl0(self.fd, PREPARE)
    }

    fn name(&self) -> String {
        format!("alsa {} Hz {:?} period {} buffer {}", self.fmt.rate, self.sample, self.period, self.buffer)
    }
}

/* ── Capture ─────────────────────────────────────────────────── */

const READI: libc::c_ulong = ioc(R, 0x51, std::mem::size_of::<XferI>());
const START: libc::c_ulong = ioc(NONE, 0x42, 0);

impl Device {
    /// `/dev/snd/pcmC<card>D<device>c`.
    pub fn capture_path(&self) -> String {
        format!("/dev/snd/pcmC{}D{}c", self.card, self.device)
    }

    /// The first capture device of the first card that has one.
    pub fn first_capture() -> Option<Device> {
        let mut found: Vec<Device> = std::fs::read_dir("/dev/snd")
            .ok()?
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                let rest = n.strip_prefix("pcmC")?.strip_suffix('c')?;
                let (c, d) = rest.split_once('D')?;
                Some(Device { card: c.parse().ok()?, device: d.parse().ok()? })
            })
            .collect();
        found.sort_by_key(|d| (d.card, d.device));
        found.into_iter().next()
    }
}

/// A capture device through the kernel interface, read with
/// `SNDRV_PCM_IOCTL_READI_FRAMES`: 16 or 32-bit, mono when the card has it
/// (else its smallest channel count), the asked rate when the card takes it.
/// The caller downmixes and converts the rate (`crate::capture`).
pub struct AlsaCapture {
    fd: i32,
    rate: u32,
    channels: u16,
    sample: SampleFormat,
    wide: Vec<i32>,
}

impl Drop for AlsaCapture {
    fn drop(&mut self) {
        let _ = ioctl0(self.fd, DROP);
        // SAFETY: the descriptor is ours.
        unsafe { libc::close(self.fd) };
    }
}

impl AlsaCapture {
    /// Opens `dev` for about `rate` Hz with a buffer of about `buffer_ms`.
    pub fn open(dev: Device, rate: u32, buffer_ms: u32) -> Result<AlsaCapture, OpenError> {
        let path = CString::new(dev.capture_path()).unwrap();
        // SAFETY: a plain open of a path we built.
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if fd < 0 {
            let e = io::Error::last_os_error();
            return Err(match e.raw_os_error() {
                Some(libc::EBUSY) => OpenError::Busy,
                Some(libc::ENOENT) | Some(libc::ENODEV) | Some(libc::ENXIO) => OpenError::NoDevice,
                _ => OpenError::Other(format!("{}: {e}", dev.capture_path())),
            });
        }
        // SAFETY: fcntl on our descriptor.
        unsafe {
            let fl = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, fl & !libc::O_NONBLOCK);
        }
        let close = |e: String| {
            // SAFETY: our descriptor.
            unsafe { libc::close(fd) };
            OpenError::Other(e)
        };
        let mut version: i32 = 0;
        ioctl(fd, PVERSION, &mut version).map_err(|e| close(format!("version: {e}")))?;

        let mut base = HwParams::any();
        base.set_mask(MASK_ACCESS, ACCESS_RW_INTERLEAVED);
        base.set_mask(MASK_SUBFORMAT, SUBFORMAT_STD);
        let mut p = base;
        ioctl(fd, HW_REFINE, &mut p).map_err(|e| close(format!("interleaved: {e}")))?;
        let sample = if p.mask_has(MASK_FORMAT, FORMAT_S16_LE) {
            SampleFormat::S16
        } else if p.mask_has(MASK_FORMAT, FORMAT_S32_LE) {
            SampleFormat::S32
        } else {
            return Err(close("no 16 or 32-bit format".into()));
        };
        base.set_mask(MASK_FORMAT, if sample == SampleFormat::S16 { FORMAT_S16_LE } else { FORMAT_S32_LE });
        let ch = p.iv(IV_CHANNELS);
        let channels = ch.min.max(1);
        base.set_iv(IV_CHANNELS, channels, channels);
        let mut q = base;
        ioctl(fd, HW_REFINE, &mut q).map_err(|e| close(format!("{channels} channels: {e}")))?;
        let range = q.iv(IV_RATE);
        let mut chosen = None;
        for r in [rate, 48_000, 44_100, 32_000, 96_000, 22_050, 8_000] {
            if r < range.min || r > range.max {
                continue;
            }
            let mut t = base;
            t.set_iv(IV_RATE, r, r);
            if ioctl(fd, HW_REFINE, &mut t).is_ok() {
                chosen = Some((r, t));
                break;
            }
        }
        let (rate, mut p) = chosen.ok_or_else(|| close(format!("no usable rate in {}..{}", range.min, range.max)))?;
        let want = (rate as u64 * buffer_ms as u64 / 1000) as u32;
        for (bmin, pmin, pmax) in [(want / 2, want / 5, want / 3), (want / 4, 0, want / 2), (0, 0, u32::MAX)] {
            let mut t = p;
            t.set_iv(IV_BUFFER_SIZE, bmin, want.max(1));
            t.set_iv(IV_PERIOD_SIZE, pmin, pmax);
            if ioctl(fd, HW_REFINE, &mut t).is_ok() {
                p = t;
                break;
            }
        }
        ioctl(fd, HW_PARAMS, &mut p).map_err(|e| close(format!("hw params: {e}")))?;
        let period = p.iv(IV_PERIOD_SIZE).min.max(1);
        let buffer = p.iv(IV_BUFFER_SIZE).min.max(period);
        let mut sw = SwParams {
            tstamp_mode: 0,
            period_step: 1,
            sleep_min: 0,
            avail_min: period as _,
            xfer_align: 1,
            // A read starts the stream; an overrun stops it (recovered on read).
            start_threshold: 1,
            stop_threshold: buffer as _,
            silence_threshold: 0,
            silence_size: 0,
            boundary: 0,
            proto: version as u32,
            tstamp_type: 0,
            reserved: [0; 56],
        };
        ioctl(fd, SW_PARAMS, &mut sw).map_err(|e| close(format!("sw params: {e}")))?;
        ioctl0(fd, PREPARE).map_err(|e| close(format!("prepare: {e}")))?;
        Ok(AlsaCapture { fd, rate, channels: channels as u16, sample, wide: Vec::new() })
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Fills `out` with whole interleaved frames (16-bit); blocks until the
    /// card has them. Returns the samples written.
    pub fn read(&mut self, out: &mut [i16]) -> io::Result<usize> {
        let ch = self.channels as usize;
        let frames = out.len() / ch;
        if frames == 0 {
            return Ok(0);
        }
        loop {
            let ptr = match self.sample {
                SampleFormat::S16 => out.as_mut_ptr() as *const libc::c_void,
                SampleFormat::S32 => {
                    self.wide.resize(frames * ch, 0);
                    self.wide.as_mut_ptr() as *const libc::c_void
                }
            };
            let mut x = XferI { result: 0, buf: ptr, frames: frames as _ };
            match ioctl(self.fd, READI, &mut x) {
                Ok(()) => {
                    let got = x.result.max(0) as usize * ch;
                    if self.sample == SampleFormat::S32 {
                        for (o, w) in out[..got].iter_mut().zip(&self.wide) {
                            *o = (*w >> 16) as i16;
                        }
                    }
                    return Ok(got);
                }
                Err(e) if e.raw_os_error() == Some(libc::EINTR) || e.raw_os_error() == Some(libc::EAGAIN) => {}
                // An overrun (the reader was late): prepare and start again.
                Err(e) if e.raw_os_error() == Some(libc::EPIPE) => {
                    ioctl0(self.fd, PREPARE)?;
                    let _ = ioctl0(self.fd, START);
                }
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_structure_sizes() {
        if cfg!(target_pointer_width = "64") {
            assert_eq!(std::mem::size_of::<HwParams>(), 608);
            assert_eq!(std::mem::size_of::<SwParams>(), 136);
            assert_eq!(std::mem::size_of::<XferI>(), 24);
        }
        // The numbers alsa-lib uses.
        assert_eq!(PREPARE, 0x4140);
        assert_eq!(DROP, 0x4143);
        if cfg!(target_pointer_width = "64") {
            assert_eq!(HW_PARAMS, 0xc260_4111);
            assert_eq!(SW_PARAMS, 0xc088_4113);
            assert_eq!(WRITEI, 0x4018_4150);
            assert_eq!(READI, 0x8018_4151);
        }
        assert_eq!(START, 0x4142);
        assert_eq!(Device { card: 0, device: 1 }.capture_path(), "/dev/snd/pcmC0D1c");
    }

    #[test]
    fn device_names() {
        assert_eq!(Device::parse("hw:1,3"), Some(Device { card: 1, device: 3 }));
        assert_eq!(Device::parse("plughw:0"), Some(Device { card: 0, device: 0 }));
        assert_eq!(Device::parse("2,1"), Some(Device { card: 2, device: 1 }));
        assert_eq!(Device::parse("default"), None);
        assert_eq!(Device { card: 1, device: 3 }.path(), "/dev/snd/pcmC1D3p");
    }
}
