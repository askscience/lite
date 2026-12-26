//! Plug-ins for the tests: one that turns the sound up or down, one that is
//! late by 100 frames or, in its second mode, 200, one that crashes when it is
//! opened, one that crashes while it plays; and an instrument.

use std::cell::Cell;
use std::ffi::{c_char, c_void, CStr};

use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::*;
use clap_sys::ext::audio_ports::*;
use clap_sys::ext::latency::*;
use clap_sys::ext::note_ports::*;
use clap_sys::ext::params::*;
use clap_sys::ext::state::*;
use clap_sys::factory::plugin_factory::*;
use clap_sys::host::clap_host;
use clap_sys::plugin::*;
use clap_sys::process::*;
use clap_sys::stream::*;
use clap_sys::version::CLAP_VERSION;

struct Features([*const c_char; 2]);
unsafe impl Sync for Features {}
static EFFECT: Features = Features([c"audio-effect".as_ptr(), std::ptr::null()]);
static INSTRUMENT: Features = Features([c"instrument".as_ptr(), std::ptr::null()]);

const fn desc(id: &'static CStr, name: &'static CStr, what: &'static Features) -> clap_plugin_descriptor {
    let e = c"".as_ptr();
    clap_plugin_descriptor { clap_version: CLAP_VERSION, id: id.as_ptr(), name: name.as_ptr(), vendor: c"Lite".as_ptr(), url: e, manual_url: e, support_url: e, version: c"1".as_ptr(), description: e, features: &raw const what.0 as *const _ }
}
static DESCS: [clap_plugin_descriptor; 5] =
    [desc(c"bad.open", c"Bad to open", &EFFECT), desc(c"good.gain", c"Gain", &EFFECT), desc(c"bad.play", c"Bad to play", &EFFECT), desc(c"good.late", c"Late", &EFFECT), desc(c"good.tone", c"Tone", &INSTRUMENT)];

struct Me {
    gain: Cell<f64>,
    mode: Cell<f64>,
    late: Cell<u32>,
    kept: std::cell::UnsafeCell<[[f32; 256]; 2]>,
    at: Cell<usize>,
    /// The keys that are down, of the instrument: number, pitch, strength.
    keys: std::cell::RefCell<Vec<(i32, f64, f64)>>,
    host: *const clap_host,
}

unsafe fn me(p: *const clap_plugin) -> &'static Me {
    &*((*p).plugin_data as *const Me)
}
unsafe fn is(p: *const clap_plugin, id: &CStr) -> bool {
    CStr::from_ptr((*(*p).desc).id) == id
}

unsafe extern "C" fn init(p: *const clap_plugin) -> bool {
    if is(p, c"bad.open") {
        libc::abort();
    }
    true
}
unsafe extern "C" fn destroy(_: *const clap_plugin) {}
unsafe extern "C" fn activate(p: *const clap_plugin, _: f64, _: u32, _: u32) -> bool {
    let m = me(p);
    m.late.set(if !is(p, c"good.late") { 0 } else if m.mode.get() > 0.5 { 200 } else { 100 });
    *m.kept.get() = [[0.0; 256]; 2];
    true
}
unsafe extern "C" fn yes(_: *const clap_plugin) -> bool {
    true
}
unsafe extern "C" fn no(_: *const clap_plugin) {}
unsafe extern "C" fn reset(p: *const clap_plugin) {
    me(p).keys.borrow_mut().clear();
}
unsafe extern "C" fn process(p: *const clap_plugin, x: *const clap_process) -> clap_process_status {
    let (x, m) = (&*x, me(p));
    let ev = &*x.in_events;
    for i in 0..ev.size.unwrap()(ev) {
        let e = ev.get.unwrap()(ev, i);
        if (*e).type_ == CLAP_EVENT_PARAM_VALUE {
            let e = &*(e as *const clap_event_param_value);
            let was = if e.param_id == 7 { &m.gain } else { &m.mode }.replace(e.value);
            if is(p, c"good.late") && e.param_id != 7 && was != e.value {
                (*m.host).request_restart.unwrap()(m.host);
            }
        }
    }
    if is(p, c"good.tone") {
        // A steady value while keys are down: their pitch and strength.
        let (mut i, n) = (0, ev.size.unwrap()(ev));
        for k in 0..x.frames_count {
            while i < n && (*ev.get.unwrap()(ev, i)).time <= k {
                let e = ev.get.unwrap()(ev, i);
                i += 1;
                let mut keys = m.keys.borrow_mut();
                match (*e).type_ {
                    CLAP_EVENT_NOTE_ON => {
                        let e = &*(e as *const clap_event_note);
                        keys.push((e.note_id, e.key as f64, e.velocity));
                    }
                    CLAP_EVENT_NOTE_OFF => keys.retain(|x| x.0 != (*(e as *const clap_event_note)).note_id),
                    CLAP_EVENT_NOTE_EXPRESSION => {
                        let e = &*(e as *const clap_event_note_expression);
                        keys.iter_mut().filter(|x| x.0 == e.note_id).for_each(|x| x.1 += e.value);
                    }
                    _ => {}
                }
            }
            let v: f64 = m.keys.borrow().iter().map(|x| x.1 / 1000.0 * x.2).sum();
            for c in 0..2 {
                *(*(*x.audio_outputs).data32.add(c)).add(k as usize) = (v * m.gain.get()) as f32;
            }
        }
        return CLAP_PROCESS_CONTINUE;
    }
    if is(p, c"bad.play") && m.gain.get() > 1.0 {
        libc::abort();
    }
    let (i, o) = (&*x.audio_inputs, &*x.audio_outputs);
    if is(p, c"good.late") {
        let (kept, at) = (&mut *m.kept.get(), m.at.get());
        for (c, kept) in kept.iter_mut().enumerate() {
            for k in 0..x.frames_count as usize {
                kept[(at + k) % 256] = *(*i.data32.add(c)).add(k);
                *(*o.data32.add(c)).add(k) = kept[(at + k + 256 - m.late.get() as usize) % 256];
            }
        }
        m.at.set((at + x.frames_count as usize) % 256);
        return CLAP_PROCESS_CONTINUE;
    }
    let key = &*x.audio_inputs.add(1);
    for c in 0..2 {
        for k in 0..x.frames_count as usize {
            // The second mode: what the other track plays, instead.
            let from = if m.mode.get() > 0.5 { key } else { i };
            *(*o.data32.add(c)).add(k) = *(*from.data32.add(c)).add(k) * m.gain.get() as f32;
        }
    }
    CLAP_PROCESS_CONTINUE
}

fn put(to: &mut [c_char], s: &CStr) {
    to.iter_mut().zip(s.to_bytes_with_nul()).for_each(|(a, b)| *a = *b as c_char);
}
unsafe extern "C" fn port_count(p: *const clap_plugin, input: bool) -> u32 {
    match (is(p, c"good.tone"), input) {
        (true, input) => !input as u32,
        (_, input) => 1 + input as u32,
    }
}
unsafe extern "C" fn note_count(p: *const clap_plugin, input: bool) -> u32 {
    (input && is(p, c"good.tone")) as u32
}
unsafe extern "C" fn note_port(_: *const clap_plugin, _: u32, _: bool, o: *mut clap_note_port_info) -> bool {
    ((*o).id, (*o).supported_dialects, (*o).preferred_dialect) = (0, CLAP_NOTE_DIALECT_CLAP, CLAP_NOTE_DIALECT_CLAP);
    true
}
unsafe extern "C" fn port(_: *const clap_plugin, i: u32, _: bool, o: *mut clap_audio_port_info) -> bool {
    (*o).id = i;
    (*o).channel_count = 2;
    true
}
unsafe extern "C" fn late(p: *const clap_plugin) -> u32 {
    me(p).late.get()
}
unsafe extern "C" fn count(_: *const clap_plugin) -> u32 {
    2
}
unsafe extern "C" fn info(_: *const clap_plugin, i: u32, o: *mut clap_param_info) -> bool {
    let o = &mut *o;
    (o.id, o.flags, o.min_value, o.max_value, o.default_value) = if i == 0 { (7, CLAP_PARAM_IS_AUTOMATABLE, 0.0, 4.0, 1.0) } else { (9, CLAP_PARAM_IS_STEPPED, 0.0, 1.0, 0.0) };
    put(&mut o.name, if i == 0 { c"Gain" } else { c"Mode" });
    put(&mut o.module, c"Main");
    true
}
unsafe extern "C" fn value(p: *const clap_plugin, id: u32, o: *mut f64) -> bool {
    *o = if id == 7 { me(p).gain.get() } else { me(p).mode.get() };
    true
}
unsafe extern "C" fn write(_: *const clap_plugin, id: u32, v: f64, o: *mut c_char, n: u32) -> bool {
    let s = if id == 9 { ["Own", "Other"][v as usize & 1].to_string() } else { format!("{v:.1} x") };
    put(std::slice::from_raw_parts_mut(o, n as usize), &std::ffi::CString::new(s).unwrap());
    true
}
unsafe extern "C" fn read(_: *const clap_plugin, _: u32, _: *const c_char, _: *mut f64) -> bool {
    false
}
unsafe extern "C" fn flush(_: *const clap_plugin, _: *const clap_input_events, _: *const clap_output_events) {}
unsafe extern "C" fn save(p: *const clap_plugin, s: *const clap_ostream) -> bool {
    let b = me(p).gain.get().to_le_bytes();
    (*s).write.unwrap()(s, b.as_ptr() as *const c_void, 8) == 8
}
unsafe extern "C" fn load(p: *const clap_plugin, s: *const clap_istream) -> bool {
    let mut b = [0u8; 8];
    let ok = (*s).read.unwrap()(s, b.as_mut_ptr() as *mut c_void, 8) == 8;
    me(p).gain.set(f64::from_le_bytes(b));
    ok
}
static PORTS: clap_plugin_audio_ports = clap_plugin_audio_ports { count: Some(port_count), get: Some(port) };
static NOTES: clap_plugin_note_ports = clap_plugin_note_ports { count: Some(note_count), get: Some(note_port) };
static LATENCY: clap_plugin_latency = clap_plugin_latency { get: Some(late) };
static PARAMS: clap_plugin_params = clap_plugin_params { count: Some(count), get_info: Some(info), get_value: Some(value), value_to_text: Some(write), text_to_value: Some(read), flush: Some(flush) };
static STATE: clap_plugin_state = clap_plugin_state { save: Some(save), load: Some(load) };

unsafe extern "C" fn extension(_: *const clap_plugin, id: *const c_char) -> *const c_void {
    match CStr::from_ptr(id) {
        i if i == CLAP_EXT_AUDIO_PORTS => &PORTS as *const _ as *const c_void,
        i if i == CLAP_EXT_NOTE_PORTS => &NOTES as *const _ as *const c_void,
        i if i == CLAP_EXT_LATENCY => &LATENCY as *const _ as *const c_void,
        i if i == CLAP_EXT_PARAMS => &PARAMS as *const _ as *const c_void,
        i if i == CLAP_EXT_STATE => &STATE as *const _ as *const c_void,
        _ => std::ptr::null(),
    }
}
unsafe extern "C" fn how_many(_: *const clap_plugin_factory) -> u32 {
    DESCS.len() as u32
}
unsafe extern "C" fn which(_: *const clap_plugin_factory, i: u32) -> *const clap_plugin_descriptor {
    &DESCS[i as usize]
}
unsafe extern "C" fn create(_: *const clap_plugin_factory, host: *const clap_host, id: *const c_char) -> *const clap_plugin {
    let Some(d) = DESCS.iter().find(|d| CStr::from_ptr(d.id) == CStr::from_ptr(id)) else { return std::ptr::null() };
    let data = Box::into_raw(Box::new(Me { gain: Cell::new(1.0), mode: Cell::new(0.0), late: Cell::new(0), kept: std::cell::UnsafeCell::new([[0.0; 256]; 2]), at: Cell::new(0), keys: Default::default(), host })) as *mut c_void;
    Box::into_raw(Box::new(clap_plugin {
        desc: d,
        plugin_data: data,
        init: Some(init),
        destroy: Some(destroy),
        activate: Some(activate),
        deactivate: Some(no),
        start_processing: Some(yes),
        stop_processing: Some(no),
        reset: Some(reset),
        process: Some(process),
        get_extension: Some(extension),
        on_main_thread: Some(no),
    }))
}
static FACTORY: clap_plugin_factory = clap_plugin_factory { get_plugin_count: Some(how_many), get_plugin_descriptor: Some(which), create_plugin: Some(create) };
unsafe extern "C" fn start(_: *const c_char) -> bool {
    true
}
unsafe extern "C" fn end() {}
unsafe extern "C" fn factory(_: *const c_char) -> *const c_void {
    &FACTORY as *const _ as *const c_void
}
#[no_mangle]
#[allow(non_upper_case_globals)]
pub static clap_entry: clap_plugin_entry = clap_plugin_entry { clap_version: CLAP_VERSION, init: Some(start), deinit: Some(end), get_factory: Some(factory) };
