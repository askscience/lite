//! The host's side of CLAP. One process holds one plug-in, so what it calls
//! back finds everything in [`HOST`].

use std::cell::UnsafeCell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::*;
use clap_sys::ext::audio_ports::*;
use clap_sys::ext::gui::*;
use clap_sys::ext::latency::*;
use clap_sys::ext::log::*;
use clap_sys::ext::note_ports::*;
use clap_sys::ext::params::*;
use clap_sys::ext::posix_fd_support::*;
use clap_sys::ext::state::*;
use clap_sys::ext::thread_check::*;
use clap_sys::ext::timer_support::*;
use clap_sys::factory::plugin_factory::*;
use clap_sys::fixedpoint::CLAP_BEATTIME_FACTOR;
use clap_sys::host::clap_host;
use clap_sys::plugin::clap_plugin;
use clap_sys::process::{clap_process, CLAP_PROCESS_ERROR};
use clap_sys::stream::{clap_istream, clap_ostream};
use clap_sys::version::{clap_version_is_compatible, CLAP_VERSION};
use lite_studio_host::{wait, wake, Block, Memory, Param, Plugin, BLOCK, DONE, MEMORY, NOTE_OFF, NOTE_ON, TUNE, PARAM, REST, SOCKET, WORK};
use serde_json::{json, Value};

/* ── what the plug-in asks of us ────────────────────────────── */

struct Asked {
    main: AtomicU64,
    audio: AtomicU64,
    callback: AtomicBool,
    restart: AtomicBool,
    changed: AtomicBool,
    closed: AtomicBool,
    /// Width << 32 | height wanted for the window; 0: none.
    size: AtomicU64,
    timers: Mutex<Vec<(u32, Duration, Instant)>>,
    fds: Mutex<Vec<(i32, u32)>>,
    /// Knobs turned in its window.
    turned: Mutex<Vec<(u32, f64)>>,
    next: AtomicU32,
}

static ASKED: Asked = Asked {
    main: AtomicU64::new(0),
    audio: AtomicU64::new(0),
    callback: AtomicBool::new(false),
    restart: AtomicBool::new(false),
    changed: AtomicBool::new(false),
    closed: AtomicBool::new(false),
    size: AtomicU64::new(0),
    timers: Mutex::new(Vec::new()),
    fds: Mutex::new(Vec::new()),
    turned: Mutex::new(Vec::new()),
    next: AtomicU32::new(1),
};

fn me() -> u64 {
    // SAFETY: a plain call.
    unsafe { libc::pthread_self() as u64 }
}

unsafe extern "C" fn is_main(_: *const clap_host) -> bool {
    ASKED.main.load(Ordering::Relaxed) == me()
}
unsafe extern "C" fn is_audio(_: *const clap_host) -> bool {
    ASKED.audio.load(Ordering::Relaxed) == me()
}
unsafe extern "C" fn log(_: *const clap_host, severity: clap_log_severity, msg: *const c_char) {
    if severity >= CLAP_LOG_WARNING && !msg.is_null() {
        eprintln!("plug-in: {}", CStr::from_ptr(msg).to_string_lossy());
    }
}
unsafe extern "C" fn rescan(_: *const clap_host, _: clap_param_rescan_flags) {
    ASKED.changed.store(true, Ordering::Release);
}
unsafe extern "C" fn clear(_: *const clap_host, _: u32, _: clap_param_clear_flags) {}
unsafe extern "C" fn flush(_: *const clap_host) {}
unsafe extern "C" fn latency_changed(_: *const clap_host) {
    ASKED.changed.store(true, Ordering::Release);
}
unsafe extern "C" fn dirty(_: *const clap_host) {
    ASKED.changed.store(true, Ordering::Release);
}
unsafe extern "C" fn can_rescan(_: *const clap_host, _: u32) -> bool {
    false
}
unsafe extern "C" fn ports_rescan(_: *const clap_host, _: u32) {}
unsafe extern "C" fn add_timer(_: *const clap_host, ms: u32, id: *mut u32) -> bool {
    let n = ASKED.next.fetch_add(1, Ordering::Relaxed);
    let every = Duration::from_millis(ms.max(10) as u64);
    ASKED.timers.lock().unwrap().push((n, every, Instant::now() + every));
    *id = n;
    true
}
unsafe extern "C" fn drop_timer(_: *const clap_host, id: u32) -> bool {
    ASKED.timers.lock().unwrap().retain(|t| t.0 != id);
    true
}
unsafe extern "C" fn add_fd(_: *const clap_host, fd: i32, flags: u32) -> bool {
    let mut v = ASKED.fds.lock().unwrap();
    v.retain(|f| f.0 != fd);
    v.push((fd, flags));
    true
}
unsafe extern "C" fn drop_fd(_: *const clap_host, fd: i32) -> bool {
    ASKED.fds.lock().unwrap().retain(|f| f.0 != fd);
    true
}
unsafe extern "C" fn hints_changed(_: *const clap_host) {}
unsafe extern "C" fn resize(_: *const clap_host, w: u32, h: u32) -> bool {
    ASKED.size.store((w as u64) << 32 | h as u64, Ordering::Release);
    true
}
unsafe extern "C" fn no_window(_: *const clap_host) -> bool {
    false
}
unsafe extern "C" fn gui_closed(_: *const clap_host, _: bool) {
    ASKED.closed.store(true, Ordering::Release);
}
unsafe extern "C" fn restart(_: *const clap_host) {
    ASKED.restart.store(true, Ordering::Release);
}
unsafe extern "C" fn nothing(_: *const clap_host) {}
unsafe extern "C" fn callback(_: *const clap_host) {
    ASKED.callback.store(true, Ordering::Release);
}

static THREADS: clap_host_thread_check = clap_host_thread_check { is_main_thread: Some(is_main), is_audio_thread: Some(is_audio) };
static LOG: clap_host_log = clap_host_log { log: Some(log) };
static PARAMS: clap_host_params = clap_host_params { rescan: Some(rescan), clear: Some(clear), request_flush: Some(flush) };
static LATENCY: clap_host_latency = clap_host_latency { changed: Some(latency_changed) };
static STATE: clap_host_state = clap_host_state { mark_dirty: Some(dirty) };
static PORTS: clap_host_audio_ports = clap_host_audio_ports { is_rescan_flag_supported: Some(can_rescan), rescan: Some(ports_rescan) };
static TIMERS: clap_host_timer_support = clap_host_timer_support { register_timer: Some(add_timer), unregister_timer: Some(drop_timer) };
static FDS: clap_host_posix_fd_support = clap_host_posix_fd_support { register_fd: Some(add_fd), modify_fd: Some(add_fd), unregister_fd: Some(drop_fd) };
static GUI: clap_host_gui = clap_host_gui { resize_hints_changed: Some(hints_changed), request_resize: Some(resize), request_show: Some(no_window), request_hide: Some(no_window), closed: Some(gui_closed) };

unsafe extern "C" fn extension(_: *const clap_host, id: *const c_char) -> *const c_void {
    macro_rules! of {
        ($($n:expr => $s:expr),*) => {
            match CStr::from_ptr(id) {
                $(i if i == $n => &$s as *const _ as *const c_void,)*
                _ => std::ptr::null(),
            }
        };
    }
    of!(CLAP_EXT_THREAD_CHECK => THREADS, CLAP_EXT_LOG => LOG, CLAP_EXT_PARAMS => PARAMS, CLAP_EXT_LATENCY => LATENCY, CLAP_EXT_STATE => STATE,
        CLAP_EXT_AUDIO_PORTS => PORTS, CLAP_EXT_TIMER_SUPPORT => TIMERS, CLAP_EXT_POSIX_FD_SUPPORT => FDS, CLAP_EXT_GUI => GUI)
}

static HOST: clap_host = clap_host {
    clap_version: CLAP_VERSION,
    host_data: std::ptr::null_mut(),
    name: c"Lite Studio".as_ptr(),
    vendor: c"Lite".as_ptr(),
    url: c"https://liteaura.eu".as_ptr(),
    version: c"1".as_ptr(),
    get_extension: Some(extension),
    request_restart: Some(restart),
    request_process: Some(nothing),
    request_callback: Some(callback),
};

/* ── a loaded plug-in ───────────────────────────────────────── */

fn text(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: a string of the plug-in's, ended by a zero.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

struct Factory(*const clap_plugin_factory);

impl Factory {
    /// Opens a file. It stays open until the process ends: some plug-ins do
    /// not survive being closed.
    fn open(path: &str) -> Result<Factory, String> {
        let c = CString::new(path).map_err(|e| e.to_string())?;
        // SAFETY: what CLAP asks of a host, in its order.
        unsafe {
            let lib = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if lib.is_null() {
                return Err(text(libc::dlerror()));
            }
            let entry = libc::dlsym(lib, c"clap_entry".as_ptr()) as *const clap_plugin_entry;
            if entry.is_null() || !clap_version_is_compatible((*entry).clap_version) {
                return Err("not a CLAP plug-in".into());
            }
            if !(*entry).init.is_some_and(|f| f(c.as_ptr())) {
                return Err("the plug-in does not start".into());
            }
            let f = (*entry).get_factory.map_or(std::ptr::null(), |f| f(CLAP_PLUGIN_FACTORY_ID.as_ptr())) as *const clap_plugin_factory;
            if f.is_null() {
                return Err("nothing in it".into());
            }
            Ok(Factory(f))
        }
    }

    fn count(&self) -> u32 {
        // SAFETY: a factory that stays.
        unsafe { (*self.0).get_plugin_count.map_or(0, |f| f(self.0)) }
    }

    fn id(&self, i: u32) -> Option<String> {
        // SAFETY: as above; the descriptor lives as long as the factory.
        let d = unsafe { (*self.0).get_plugin_descriptor.map_or(std::ptr::null(), |f| f(self.0, i)) };
        (!d.is_null()).then(|| text(unsafe { (*d).id }))
    }

    fn create(&self, id: &str) -> Result<Loaded, String> {
        let c = CString::new(id).map_err(|e| e.to_string())?;
        // SAFETY: HOST is there for good.
        unsafe {
            let p = (*self.0).create_plugin.map_or(std::ptr::null(), |f| f(self.0, &HOST, c.as_ptr()));
            if p.is_null() {
                return Err(format!("no plug-in {id}"));
            }
            if !(*p).init.is_some_and(|f| f(p)) {
                return Err("the plug-in does not start".into());
            }
            Ok(Loaded(p))
        }
    }
}

#[derive(Clone, Copy)]
struct Loaded(*const clap_plugin);

// SAFETY: CLAP says which thread may call what, and the code below keeps to it.
unsafe impl Send for Loaded {}
unsafe impl Sync for Loaded {}

/// The channels of each port, those of the first being the ones we use.
fn ports(p: Loaded, input: bool) -> Vec<u32> {
    let Some(x) = p.ext::<clap_plugin_audio_ports>(CLAP_EXT_AUDIO_PORTS) else { return Vec::new() };
    // SAFETY: zeroes are a valid info, and the plug-in fills it.
    unsafe {
        let n = x.count.map_or(0, |f| f(p.0, input));
        (0..n)
            .map(|i| {
                let mut info: clap_audio_port_info = std::mem::zeroed();
                if x.get.is_some_and(|f| f(p.0, i, input, &mut info)) { info.channel_count } else { 0 }
            })
            .collect()
    }
}

impl Loaded {
    fn ext<T>(&self, id: &CStr) -> Option<&'static T> {
        // SAFETY: an extension is there as long as its plug-in, which is
        // never destroyed before the process ends.
        unsafe { ((*self.0).get_extension?(self.0, id.as_ptr()) as *const T).as_ref() }
    }

    fn write(&self, x: &clap_plugin_params, id: u32, v: f64) -> Option<String> {
        let mut s = [0 as c_char; 128];
        // SAFETY: a buffer of the size we say.
        unsafe { x.value_to_text?(self.0, id, v, s.as_mut_ptr(), s.len() as u32).then(|| text(s.as_ptr())) }
    }

    fn params(&self) -> Vec<Param> {
        let Some(x) = self.ext::<clap_plugin_params>(CLAP_EXT_PARAMS) else { return Vec::new() };
        // SAFETY: as for the ports.
        let n = unsafe { x.count.map_or(0, |f| f(self.0)) };
        (0..n)
            .filter_map(|i| {
                let mut p: clap_param_info = unsafe { std::mem::zeroed() };
                if !unsafe { x.get_info?(self.0, i, &mut p) } || p.flags & (CLAP_PARAM_IS_HIDDEN | CLAP_PARAM_IS_READONLY | CLAP_PARAM_IS_BYPASS) != 0 {
                    return None;
                }
                let stepped = p.flags & (CLAP_PARAM_IS_STEPPED | CLAP_PARAM_IS_ENUM) != 0;
                let span = p.max_value - p.min_value;
                // Names worth a list: not those of plain numbers.
                let mut choices = Vec::new();
                if stepped && (1.0..64.0).contains(&span) {
                    choices = (0..=span as u32).map(|k| self.write(x, p.id, p.min_value + k as f64).unwrap_or_default()).collect();
                    if choices.iter().any(|c| c.is_empty()) || choices.iter().all(|c| c.trim_end_matches(char::is_alphabetic).trim().parse::<f64>().is_ok()) {
                        choices.clear();
                    }
                }
                Some(Param { id: p.id, name: text(p.name.as_ptr()), module: text(p.module.as_ptr()), min: p.min_value, max: p.max_value, default: p.default_value, stepped, automatable: p.flags & CLAP_PARAM_IS_AUTOMATABLE != 0, choices })
            })
            .collect()
    }

    fn about(&self) -> Plugin {
        // SAFETY: the descriptor of a living plug-in; a list ended by null.
        unsafe {
            let d = &*(*self.0).desc;
            let mut features = Vec::new();
            let mut f = d.features;
            while !f.is_null() && !(*f).is_null() {
                features.push(text(*f));
                f = f.add(1);
            }
            let (ins, outs) = (ports(*self, true), ports(*self, false));
            let notes = self.ext::<clap_plugin_note_ports>(CLAP_EXT_NOTE_PORTS).is_some_and(|x| x.count.is_some_and(|f| f(self.0, true) > 0));
            Plugin {
                id: text(d.id),
                name: text(d.name),
                vendor: text(d.vendor),
                features,
                ins: ins.first().copied().unwrap_or(0),
                outs: outs.first().copied().unwrap_or(0),
                side: ins.len() > 1,
                notes,
                window: self.ext::<clap_plugin_gui>(CLAP_EXT_GUI).is_some_and(|g| g.is_api_supported.is_some_and(|f| f(self.0, CLAP_WINDOW_API_X11.as_ptr(), false))),
                params: self.params(),
            }
        }
    }

    fn state(&self) -> Option<Vec<u8>> {
        unsafe extern "C" fn put(s: *const clap_ostream, b: *const c_void, n: u64) -> i64 {
            (*((*s).ctx as *mut Vec<u8>)).extend_from_slice(std::slice::from_raw_parts(b as *const u8, n as usize));
            n as i64
        }
        let x = self.ext::<clap_plugin_state>(CLAP_EXT_STATE)?;
        let mut v: Vec<u8> = Vec::new();
        let s = clap_ostream { ctx: &mut v as *mut _ as *mut c_void, write: Some(put) };
        // SAFETY: the stream and what it writes into outlive the call.
        unsafe { x.save?(self.0, &s) }.then_some(v)
    }

    fn set_state(&self, v: &[u8]) -> bool {
        unsafe extern "C" fn get(s: *const clap_istream, b: *mut c_void, n: u64) -> i64 {
            let left = &mut *((*s).ctx as *mut &[u8]);
            let n = left.len().min(n as usize);
            std::ptr::copy_nonoverlapping(left.as_ptr(), b as *mut u8, n);
            *left = &left[n..];
            n as i64
        }
        let Some(x) = self.ext::<clap_plugin_state>(CLAP_EXT_STATE) else { return false };
        let mut left = v;
        let s = clap_istream { ctx: &mut left as *mut _ as *mut c_void, read: Some(get) };
        // SAFETY: as above.
        unsafe { x.load.is_some_and(|f| f(self.0, &s)) }
    }
}

pub fn scan(path: &str, from: u32) {
    ASKED.main.store(me(), Ordering::Relaxed);
    if let Ok(f) = Factory::open(path) {
        for i in from..f.count() {
            say(&json!({ "next": i }));
            let Some(id) = f.id(i) else { continue };
            if let Ok(p) = f.create(&id) {
                say(&serde_json::to_value(p.about()).unwrap_or_default());
                // SAFETY: created just now, never activated.
                unsafe {
                    if let Some(f) = (*p.0).destroy {
                        f(p.0)
                    }
                }
            }
        }
    }
    say(&json!({ "end": true }));
    // Not through the plug-in's own farewells, where some crash.
    unsafe { libc::_exit(0) };
}

fn say(v: &Value) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{v}").and_then(|_| o.flush());
}

/* ── playing ────────────────────────────────────────────────── */

/// The events of a block, as CLAP reads them.
#[repr(C)]
union Any {
    head: clap_event_header,
    note: clap_event_note,
    param: clap_event_param_value,
    express: clap_event_note_expression,
}

unsafe extern "C" fn how_many(l: *const clap_input_events) -> u32 {
    (*((*l).ctx as *const Vec<Any>)).len() as u32
}
unsafe extern "C" fn which(l: *const clap_input_events, i: u32) -> *const clap_event_header {
    (&*((*l).ctx as *const Vec<Any>)).get(i as usize).map_or(std::ptr::null(), |e| &e.head)
}
unsafe extern "C" fn out(_: *const clap_output_events, e: *const clap_event_header) -> bool {
    if (*e).space_id == CLAP_CORE_EVENT_SPACE_ID && (*e).type_ == CLAP_EVENT_PARAM_VALUE {
        let p = &*(e as *const clap_event_param_value);
        // Never waited for on this thread.
        if let Ok(mut v) = ASKED.turned.try_lock() {
            match v.iter_mut().find(|t| t.0 == p.param_id) {
                Some(t) => t.1 = p.value,
                None => v.push((p.param_id, p.value)),
            }
        }
    }
    true
}

/// The buffers of all its ports: what we do not use is silent, or thrown away.
struct Sound {
    data: Vec<Box<[UnsafeCell<[f32; BLOCK]>]>>,
    /// What the buffers point to.
    _pointers: Vec<Vec<*mut f32>>,
    buffers: Vec<clap_audio_buffer>,
}

impl Sound {
    fn new(channels: &[u32]) -> Sound {
        let data: Vec<Box<[UnsafeCell<[f32; BLOCK]>]>> = channels.iter().map(|c| (0..*c).map(|_| UnsafeCell::new([0.0; BLOCK])).collect()).collect();
        let mut pointers: Vec<Vec<*mut f32>> = data.iter().map(|p| p.iter().map(|c| c.get() as *mut f32).collect()).collect();
        let buffers = pointers.iter_mut().map(|p| clap_audio_buffer { data32: p.as_mut_ptr(), data64: std::ptr::null_mut(), channel_count: p.len() as u32, latency: 0, constant_mask: 0 }).collect();
        Sound { data, _pointers: pointers, buffers }
    }

    /// Writes a stereo sound into port `i`; one channel gets both.
    fn put(&mut self, i: usize, x: &[[f32; BLOCK]; 2], n: usize) {
        let Some(p) = self.data.get_mut(i) else { return };
        if let [one] = &mut p[..] {
            one.get_mut()[..n].iter_mut().zip(x[0].iter().zip(&x[1])).for_each(|(o, (a, b))| *o = (a + b) * 0.5);
            return;
        }
        for (c, x) in p.iter_mut().zip(x) {
            c.get_mut()[..n].copy_from_slice(&x[..n]);
        }
    }

    fn get(&mut self, i: usize, x: &mut [[f32; BLOCK]; 2], n: usize) {
        let Some(p) = self.data.get_mut(i).filter(|p| !p.is_empty()) else { return };
        let last = p.len() - 1;
        for (c, x) in x.iter_mut().enumerate() {
            x[..n].copy_from_slice(&p[c.min(last)].get_mut()[..n]);
        }
    }
}

/// The audio thread: waits for Studio's turn, plays a block, hands it back.
/// While the window is open and nothing plays, the plug-in gets silence now
/// and then, or its knobs would be stuck.
fn play(p: Loaded, memory: Memory, on: std::sync::Arc<Running>) {
    ASKED.audio.store(me(), Ordering::Relaxed);
    // SAFETY: failing changes nothing.
    unsafe {
        let s = libc::sched_param { sched_priority: 10, ..std::mem::zeroed() };
        libc::pthread_setschedparam(libc::pthread_self(), libc::SCHED_RR, &s);
    }
    let (mut ins, mut outs) = (Sound::new(&ports(p, true)), Sound::new(&ports(p, false)));
    let mut events: Vec<Any> = Vec::with_capacity(lite_studio_host::EVENTS);
    let mut time = 0i64;
    let turn = memory.turn();
    let mut started = false;
    // SAFETY: numbers, all of them zero.
    let mut idle: Box<Block> = unsafe { Box::new(std::mem::zeroed()) };
    idle.frames = BLOCK as u32;
    idle.tempo = 120.0;
    loop {
        // SAFETY: this is the audio thread, and the plug-in is active.
        unsafe {
            if on.stop.load(Ordering::Acquire) {
                if started {
                    (*p.0).stop_processing.inspect(|f| f(p.0));
                }
                return;
            }
            if !started {
                started = (*p.0).start_processing.is_none_or(|f| f(p.0));
            }
        }
        let now = turn.load(Ordering::Acquire);
        let work = now == WORK;
        if !work {
            let open = on.open.load(Ordering::Relaxed);
            wait(turn, now, Some(Duration::from_millis(if open { 30 } else { 200 })));
            if turn.load(Ordering::Acquire) == WORK || !open {
                continue;
            }
        }
        // SAFETY: with WORK it is our turn; otherwise the page is our own.
        let g = unsafe { if work { &mut (*memory.page()).block } else { &mut *idle } };
        let n = (g.frames as usize).min(BLOCK);
        events.clear();
        for e in &g.event[..(g.events as usize).min(lite_studio_host::EVENTS)] {
            let head = |size: usize, type_| clap_event_header { size: size as u32, time: e.time.min(n as u32 - 1), space_id: CLAP_CORE_EVENT_SPACE_ID, type_, flags: 0 };
            match e.what {
                NOTE_ON | NOTE_OFF => events.push(Any {
                    note: clap_event_note { header: head(std::mem::size_of::<clap_event_note>(), if e.what == NOTE_ON { CLAP_EVENT_NOTE_ON } else { CLAP_EVENT_NOTE_OFF }), note_id: e.id as i32, port_index: 0, channel: 0, key: e.key as i16, velocity: e.value },
                }),
                PARAM => events.push(Any {
                    param: clap_event_param_value { header: head(std::mem::size_of::<clap_event_param_value>(), CLAP_EVENT_PARAM_VALUE), param_id: e.id, cookie: std::ptr::null_mut(), note_id: -1, port_index: -1, channel: -1, key: -1, value: e.value },
                }),
                TUNE => events.push(Any {
                    express: clap_event_note_expression { header: head(std::mem::size_of::<clap_event_note_expression>(), CLAP_EVENT_NOTE_EXPRESSION), expression_id: CLAP_NOTE_EXPRESSION_TUNING, note_id: e.id as i32, port_index: 0, channel: 0, key: e.key as i16, value: e.value },
                }),
                // SAFETY: the audio thread's to call.
                _ => unsafe {
                    (*p.0).reset.inspect(|f| f(p.0));
                },
            }
        }
        ins.put(0, &g.input, n);
        if g.keyed != 0 {
            ins.put(1, &g.side, n);
        } else {
            ins.put(1, &[[0.0; BLOCK]; 2], n);
        }
        let mut flags = CLAP_TRANSPORT_HAS_TEMPO | CLAP_TRANSPORT_HAS_BEATS_TIMELINE | CLAP_TRANSPORT_HAS_SECONDS_TIMELINE | CLAP_TRANSPORT_HAS_TIME_SIGNATURE;
        if g.playing != 0 {
            flags |= CLAP_TRANSPORT_IS_PLAYING;
        }
        let fixed = |x: f64| (x * CLAP_BEATTIME_FACTOR as f64) as i64;
        let bar = (g.beat / 4.0).floor();
        let transport = clap_event_transport {
            header: clap_event_header { size: std::mem::size_of::<clap_event_transport>() as u32, time: 0, space_id: CLAP_CORE_EVENT_SPACE_ID, type_: CLAP_EVENT_TRANSPORT, flags: 0 },
            flags,
            song_pos_beats: fixed(g.beat),
            song_pos_seconds: fixed(g.beat * 60.0 / g.tempo.max(1.0)),
            tempo: g.tempo,
            tempo_inc: 0.0,
            loop_start_beats: 0,
            loop_end_beats: 0,
            loop_start_seconds: 0,
            loop_end_seconds: 0,
            bar_start: fixed(bar * 4.0),
            bar_number: bar as i32,
            tsig_num: 4,
            tsig_denom: 4,
        };
        let input = clap_input_events { ctx: &events as *const _ as *mut c_void, size: Some(how_many), get: Some(which) };
        let output = clap_output_events { ctx: std::ptr::null_mut(), try_push: Some(out) };
        let block = clap_process {
            steady_time: time,
            frames_count: n as u32,
            transport: &transport,
            audio_inputs: ins.buffers.as_ptr(),
            audio_outputs: outs.buffers.as_mut_ptr(),
            audio_inputs_count: ins.buffers.len() as u32,
            audio_outputs_count: outs.buffers.len() as u32,
            in_events: &input,
            out_events: &output,
        };
        // SAFETY: everything it points to outlives the call.
        let ok = started && n > 0 && unsafe { (*p.0).process.is_some_and(|f| f(p.0, &block) != CLAP_PROCESS_ERROR) };
        time += n as i64;
        if work {
            if ok {
                outs.get(0, &mut g.output, n);
            } else {
                g.output = g.input;
            }
            turn.store(DONE, Ordering::Release);
            wake(turn);
        }
    }
}

struct Running {
    stop: AtomicBool,
    open: AtomicBool,
}

/// The plug-in, active: its audio thread runs.
struct Active {
    p: Loaded,
    on: std::sync::Arc<Running>,
    thread: Option<std::thread::JoinHandle<()>>,
    rate: f64,
}

impl Active {
    fn start(&mut self) -> Result<(), String> {
        // SAFETY: on the main thread, not active yet.
        if !unsafe { (*self.p.0).activate.is_some_and(|f| f(self.p.0, self.rate, 1, BLOCK as u32)) } {
            return Err("the plug-in cannot play at this rate".into());
        }
        let memory = Memory::map(MEMORY).map_err(|e| e.to_string())?;
        self.on.stop.store(false, Ordering::Release);
        memory.late().store(self.latency().min(lite_studio_host::MOST_LATE), Ordering::Relaxed);
        let (p, on) = (self.p, self.on.clone());
        self.thread = Some(std::thread::spawn(move || play(p, memory, on)));
        Ok(())
    }

    fn stop(&mut self) {
        self.on.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
            // SAFETY: on the main thread, its audio thread gone.
            unsafe { (*self.p.0).deactivate.inspect(|f| f(self.p.0)) };
        }
    }

    fn latency(&self) -> u32 {
        // SAFETY: on the main thread, active.
        self.p.ext::<clap_plugin_latency>(CLAP_EXT_LATENCY).and_then(|x| x.get).map_or(0, |f| unsafe { f(self.p.0) })
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

fn hex(v: &[u8]) -> String {
    v.iter().flat_map(|b| [HEX[(b >> 4) as usize] as char, HEX[(b & 15) as usize] as char]).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    s.as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
}

pub fn run() {
    ASKED.main.store(me(), Ordering::Relaxed);
    // SAFETY: the socket Studio left open for us.
    let mut line = unsafe { UnixStream::from_raw_fd(SOCKET) };
    let mut plug: Option<Active> = None;
    let mut got: Vec<u8> = Vec::new();
    let mut buf = [0u8; 65536];
    loop {
        // What the plug-in watches, and us.
        let mut fds = vec![libc::pollfd { fd: SOCKET, events: libc::POLLIN, revents: 0 }];
        for (fd, f) in ASKED.fds.lock().unwrap().iter() {
            let ev = |b, e| if f & b != 0 { e } else { 0 };
            fds.push(libc::pollfd { fd: *fd, events: ev(CLAP_POSIX_FD_READ, libc::POLLIN) | ev(CLAP_POSIX_FD_WRITE, libc::POLLOUT), revents: 0 });
        }
        let now = Instant::now();
        let next = ASKED.timers.lock().unwrap().iter().map(|t| t.2.saturating_duration_since(now)).min();
        let open = plug.as_ref().is_some_and(|a| a.on.open.load(Ordering::Relaxed));
        let most = next.unwrap_or(Duration::from_secs(1)).min(Duration::from_millis(if open { 30 } else { 250 }));
        // SAFETY: a list of the length we say.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, most.as_millis() as i32) };
        if fds[0].revents != 0 {
            match line.read(&mut buf) {
                Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                // Studio is gone.
                _ => unsafe { libc::_exit(0) },
            }
            while let Some(i) = got.iter().position(|b| *b == b'\n') {
                let l: Vec<u8> = got.drain(..=i).collect();
                let v: Value = serde_json::from_slice(&l).unwrap_or_default();
                let a = answer(&mut plug, &v).unwrap_or_else(|e| json!({ "error": e }));
                let _ = line.write_all(format!("{a}\n").as_bytes());
            }
        }
        let Some(a) = &mut plug else { continue };
        let p = a.p;
        // SAFETY: all of these on the main thread, as CLAP asks.
        unsafe {
            if ASKED.callback.swap(false, Ordering::AcqRel) {
                (*p.0).on_main_thread.inspect(|f| f(p.0));
            }
            if let Some(f) = p.ext::<clap_plugin_posix_fd_support>(CLAP_EXT_POSIX_FD_SUPPORT).and_then(|x| x.on_fd) {
                for x in fds[1..].iter().filter(|x| x.revents != 0) {
                    let to = |e, b| if x.revents & e != 0 { b } else { 0 };
                    f(p.0, x.fd, to(libc::POLLIN, CLAP_POSIX_FD_READ) | to(libc::POLLOUT, CLAP_POSIX_FD_WRITE) | to(libc::POLLERR | libc::POLLHUP, CLAP_POSIX_FD_ERROR));
                }
            }
            if let Some(f) = p.ext::<clap_plugin_timer_support>(CLAP_EXT_TIMER_SUPPORT).and_then(|x| x.on_timer) {
                let now = Instant::now();
                let mut due = Vec::new();
                for t in ASKED.timers.lock().unwrap().iter_mut().filter(|t| t.2 <= now) {
                    t.2 = now + t.1;
                    due.push(t.0);
                }
                due.into_iter().for_each(|t| f(p.0, t));
            }
        }
        if ASKED.restart.swap(false, Ordering::AcqRel) {
            a.stop();
            if a.start().is_err() {
                // SAFETY: Studio goes on without us.
                unsafe { libc::_exit(1) };
            }
        }
        let turned = std::mem::take(&mut *ASKED.turned.lock().unwrap());
        let mut said: Vec<Value> = turned.into_iter().map(|(id, v)| json!({ "said": "param", "id": id, "value": v })).collect();
        if ASKED.changed.swap(false, Ordering::AcqRel) {
            said.push(json!({ "said": "changed" }));
        }
        if ASKED.closed.swap(false, Ordering::AcqRel) {
            a.on.open.store(false, Ordering::Relaxed);
            said.push(json!({ "said": "closed" }));
        }
        for v in said {
            let _ = line.write_all(format!("{v}\n").as_bytes());
        }
    }
}

fn answer(plug: &mut Option<Active>, v: &Value) -> Result<Value, String> {
    let what = v["do"].as_str().unwrap_or("");
    if what == "load" {
        let p = Factory::open(v["file"].as_str().unwrap_or(""))?.create(v["id"].as_str().unwrap_or(""))?;
        let about = p.about();
        let mut a = Active { p, on: std::sync::Arc::new(Running { stop: AtomicBool::new(false), open: AtomicBool::new(false) }), thread: None, rate: v["rate"].as_f64().unwrap_or(48_000.0) };
        a.start()?;
        *plug = Some(a);
        return Ok(json!({ "plugin": about  }));
    }
    let a = plug.as_mut().ok_or("nothing is loaded")?;
    let params = a.p.ext::<clap_plugin_params>(CLAP_EXT_PARAMS);
    match what {
        "nothing" => Ok(json!({})),
        "state" => Ok(json!({ "state": a.p.state().map(|s| hex(&s)) })),
        "set_state" => {
            let s = v["state"].as_str().and_then(unhex).ok_or("not a state")?;
            if a.p.set_state(&s) { Ok(json!({})) } else { Err("the plug-in does not take its state back".into()) }
        }
        "values" => {
            let get = |id: u32| {
                let mut x = 0.0;
                // SAFETY: on the main thread; it writes one number.
                params.and_then(|p| p.get_value).is_some_and(|f| unsafe { f(a.p.0, id, &mut x) }).then_some(x)
            };
            Ok(json!({ "values": a.p.params().iter().filter_map(|p| Some((p.id, get(p.id)?))).collect::<Vec<_>>() }))
        }
        "text" => Ok(json!({ "text": params.and_then(|x| a.p.write(x, v["id"].as_u64().unwrap_or(0) as u32, v["value"].as_f64().unwrap_or(0.0))) })),
        _ => Err(format!("cannot do {what}")),
    }
}

const _: () = assert!(REST != WORK);
