//! The host's side of VST3. Values go from 0 to 1 there: one with steps is
//! told to Studio as whole numbers, from 0 on.

use std::cell::{Cell, RefCell, UnsafeCell};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use lite_studio_host::{Block, Param, Plugin, BLOCK, EVENTS, NOTE_OFF, NOTE_ON, PARAM, TUNE};
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComWrapper, Interface};

use crate::run::{hex, unhex, File, Inside, Sound, Wires, ASKED};

const AUDIO: MediaType = MediaTypes_::kAudio as MediaType;
const NOTES: MediaType = MediaTypes_::kEvent as MediaType;
const IN: BusDirection = BusDirections_::kInput as BusDirection;
const OUT: BusDirection = BusDirections_::kOutput as BusDirection;
/// Of the one plug-in there is.
static RATE: AtomicU64 = AtomicU64::new(0);

fn narrow(s: &[c_char]) -> String {
    let b: Vec<u8> = s.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&b).trim().to_string()
}

fn wide(s: &[TChar]) -> String {
    let b: Vec<u16> = s.iter().take_while(|c| **c != 0).map(|c| *c as u16).collect();
    String::from_utf16_lossy(&b).trim().to_string()
}

fn into_wide(s: &str, to: &mut [TChar]) {
    let last = to.len() - 1;
    to.iter_mut().zip(s.encode_utf16().chain([0])).for_each(|(a, b)| *a = b as TChar);
    to[last] = 0;
}

/* ── what the plug-in asks of us ────────────────────────────── */

/// Who we are, and the messages its two halves send each other.
struct Host;

impl Class for Host {
    type Interfaces = (IHostApplication, IComponentHandler);
}

impl IHostApplicationTrait for Host {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        into_wide("Lite Studio", &mut *name);
        kResultOk
    }

    unsafe fn createInstance(&self, cid: *mut TUID, iid: *mut TUID, obj: *mut *mut c_void) -> tresult {
        *obj = std::ptr::null_mut();
        let made = match *cid {
            c if c == IMessage_iid => ComWrapper::new(Message::default()).to_com_ptr::<FUnknown>(),
            c if c == IAttributeList_iid => ComWrapper::new(Attributes::default()).to_com_ptr::<FUnknown>(),
            _ => None,
        };
        let Some(made) = made else { return kNoInterface };
        let p = made.as_ptr();
        ((*(*p).vtbl).queryInterface)(p, iid, obj)
    }
}

impl IComponentHandlerTrait for Host {
    unsafe fn beginEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        ASKED.turn(id, value);
        kResultOk
    }
    unsafe fn endEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        let any = (RestartFlags_::kLatencyChanged | RestartFlags_::kReloadComponent | RestartFlags_::kIoChanged) as int32;
        (if flags & any != 0 { &ASKED.restart } else { &ASKED.changed }).store(true, Ordering::Release);
        kResultOk
    }
}

#[derive(Default)]
struct Message {
    id: RefCell<CString>,
    with: RefCell<Option<ComWrapper<Attributes>>>,
}

impl Class for Message {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for Message {
    unsafe fn getMessageID(&self) -> FIDString {
        self.id.borrow().as_ptr()
    }
    unsafe fn setMessageID(&self, id: FIDString) {
        *self.id.borrow_mut() = if id.is_null() { CString::default() } else { CStr::from_ptr(id).to_owned() };
    }
    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        // Ours, only lent.
        self.with.borrow_mut().get_or_insert_with(|| ComWrapper::new(Attributes::default())).as_com_ref::<IAttributeList>().map_or(std::ptr::null_mut(), |p| p.as_ptr())
    }
}

enum Attribute {
    Int(i64),
    Float(f64),
    Text(Vec<TChar>),
    Bytes(Vec<u8>),
}

#[derive(Default)]
struct Attributes(RefCell<HashMap<CString, Attribute>>);

impl Class for Attributes {
    type Interfaces = (IAttributeList,);
}

impl Attributes {
    unsafe fn set(&self, id: IAttributeList_::AttrID, a: Attribute) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        self.0.borrow_mut().insert(CStr::from_ptr(id).to_owned(), a);
        kResultOk
    }

    unsafe fn get(&self, id: IAttributeList_::AttrID, take: impl FnOnce(&Attribute) -> bool) -> tresult {
        if !id.is_null() && self.0.borrow().get(CStr::from_ptr(id)).is_some_and(take) { kResultOk } else { kResultFalse }
    }
}

impl IAttributeListTrait for Attributes {
    unsafe fn setInt(&self, id: IAttributeList_::AttrID, v: int64) -> tresult {
        self.set(id, Attribute::Int(v))
    }
    unsafe fn getInt(&self, id: IAttributeList_::AttrID, to: *mut int64) -> tresult {
        self.get(id, |a| if let Attribute::Int(v) = a { *to = *v; true } else { false })
    }
    unsafe fn setFloat(&self, id: IAttributeList_::AttrID, v: f64) -> tresult {
        self.set(id, Attribute::Float(v))
    }
    unsafe fn getFloat(&self, id: IAttributeList_::AttrID, to: *mut f64) -> tresult {
        self.get(id, |a| if let Attribute::Float(v) = a { *to = *v; true } else { false })
    }
    unsafe fn setString(&self, id: IAttributeList_::AttrID, s: *const TChar) -> tresult {
        let mut v = Vec::new();
        let mut p = s;
        while !p.is_null() && *p != 0 {
            v.push(*p);
            p = p.add(1);
        }
        v.push(0);
        self.set(id, Attribute::Text(v))
    }
    unsafe fn getString(&self, id: IAttributeList_::AttrID, to: *mut TChar, bytes: uint32) -> tresult {
        self.get(id, |a| {
            let (Attribute::Text(v), room) = (a, bytes as usize / size_of::<TChar>()) else { return false };
            if room == 0 {
                return false;
            }
            let n = v.len().min(room);
            std::ptr::copy_nonoverlapping(v.as_ptr(), to, n);
            *to.add(n - 1) = 0;
            true
        })
    }
    unsafe fn setBinary(&self, id: IAttributeList_::AttrID, data: *const c_void, bytes: uint32) -> tresult {
        let v = if data.is_null() { Vec::new() } else { std::slice::from_raw_parts(data as *const u8, bytes as usize).to_vec() };
        self.set(id, Attribute::Bytes(v))
    }
    unsafe fn getBinary(&self, id: IAttributeList_::AttrID, data: *mut *const c_void, bytes: *mut uint32) -> tresult {
        self.get(id, |a| {
            let Attribute::Bytes(v) = a else { return false };
            (*data, *bytes) = (v.as_ptr() as *const c_void, v.len() as u32);
            true
        })
    }
}

/// Bytes it writes its state to, and reads it from.
#[derive(Default)]
struct Bytes {
    data: RefCell<Vec<u8>>,
    at: Cell<usize>,
}

impl Class for Bytes {
    type Interfaces = (IBStream,);
}

impl IBStreamTrait for Bytes {
    unsafe fn read(&self, to: *mut c_void, n: int32, done: *mut int32) -> tresult {
        let (d, at) = (self.data.borrow(), self.at.get());
        let k = d.len().saturating_sub(at).min(n.max(0) as usize);
        std::ptr::copy_nonoverlapping(d.as_ptr().add(at.min(d.len())), to as *mut u8, k);
        self.at.set(at + k);
        if !done.is_null() {
            *done = k as int32;
        }
        kResultOk
    }
    unsafe fn write(&self, from: *mut c_void, n: int32, done: *mut int32) -> tresult {
        let (mut d, at, n) = (self.data.borrow_mut(), self.at.get(), n.max(0) as usize);
        if d.len() < at + n {
            d.resize(at + n, 0);
        }
        if n > 0 {
            d[at..at + n].copy_from_slice(std::slice::from_raw_parts(from as *const u8, n));
        }
        self.at.set(at + n);
        if !done.is_null() {
            *done = n as int32;
        }
        kResultOk
    }
    unsafe fn seek(&self, pos: int64, mode: int32, now: *mut int64) -> tresult {
        let from = match mode {
            0 => 0,
            1 => self.at.get() as i64,
            _ => self.data.borrow().len() as i64,
        };
        self.at.set((from + pos).max(0) as usize);
        if !now.is_null() {
            *now = self.at.get() as i64;
        }
        kResultOk
    }
    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        *pos = self.at.get() as i64;
        kResultOk
    }
}

fn bytes(v: &[u8]) -> ComWrapper<Bytes> {
    ComWrapper::new(Bytes { data: RefCell::new(v.to_vec()), at: Cell::new(0) })
}

fn stream(b: &ComWrapper<Bytes>) -> *mut IBStream {
    b.as_com_ref::<IBStream>().map_or(std::ptr::null_mut(), |p| p.as_ptr())
}

/* ── the file ───────────────────────────────────────────────── */

struct Factory(ComPtr<IPluginFactory>, ComWrapper<Host>);

/// The library in a `.vst3` folder, or the file itself.
fn library(path: &str) -> std::path::PathBuf {
    let p = std::path::Path::new(path);
    let inside = p.join(format!("Contents/{}-linux", std::env::consts::ARCH));
    match std::fs::read_dir(inside).ok().and_then(|d| d.flatten().map(|e| e.path()).find(|f| f.extension().is_some_and(|x| x == "so"))) {
        Some(f) => f,
        None => p.into(),
    }
}

pub fn open(path: &str) -> Result<Box<dyn File>, String> {
    let c = CString::new(library(path).to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: what VST3 asks of a host, in its order.
    unsafe {
        let lib = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if lib.is_null() {
            return Err(CStr::from_ptr(libc::dlerror()).to_string_lossy().into_owned());
        }
        let of = |n: &CStr| libc::dlsym(lib, n.as_ptr());
        let (enter, get) = (of(c"ModuleEntry"), of(c"GetPluginFactory"));
        if get.is_null() {
            return Err("not a VST3 plug-in".into());
        }
        if !enter.is_null() && !std::mem::transmute::<*mut c_void, extern "system" fn(*mut c_void) -> bool>(enter)(lib) {
            return Err("the plug-in does not start".into());
        }
        let f = std::mem::transmute::<*mut c_void, extern "system" fn() -> *mut IPluginFactory>(get)();
        let f = ComPtr::from_raw(f).ok_or("nothing in it")?;
        let host = ComWrapper::new(Host);
        if let (Some(f), Some(h)) = (f.cast::<IPluginFactory3>(), host.as_com_ref::<FUnknown>()) {
            f.setHostContext(h.as_ptr());
        }
        Ok(Box::new(Factory(f, host)))
    }
}

/// What a file says of one of its plug-ins.
struct Card {
    name: String,
    vendor: String,
    /// `Fx`, `Reverb`, `Instrument`...
    what: Vec<String>,
}

impl Factory {
    unsafe fn class(&self, i: u32) -> Option<PClassInfo> {
        let mut c: PClassInfo = std::mem::zeroed();
        (self.0.getClassInfo(i as i32, &mut c) == kResultOk && narrow(&c.category) == "Audio Module Class").then_some(c)
    }

    unsafe fn card(&self, id: &[u8]) -> Card {
        let mut all: PFactoryInfo = std::mem::zeroed();
        self.0.getFactoryInfo(&mut all);
        let mut card = Card { name: String::new(), vendor: narrow(&all.vendor), what: Vec::new() };
        let two = self.0.cast::<IPluginFactory2>();
        for i in 0..self.count() {
            let Some(c) = self.class(i).filter(|c| c.cid.iter().zip(id).all(|(a, b)| *a as u8 == *b)) else { continue };
            card.name = narrow(&c.name);
            let mut more: PClassInfo2 = std::mem::zeroed();
            if two.as_ref().is_some_and(|f| f.getClassInfo2(i as i32, &mut more) == kResultOk) {
                card.what = narrow(&more.subCategories).split('|').filter(|s| !s.is_empty()).map(String::from).collect();
                let v = narrow(&more.vendor);
                if !v.is_empty() {
                    card.vendor = v;
                }
            }
            break;
        }
        card
    }
}

impl File for Factory {
    fn count(&self) -> u32 {
        // SAFETY: a factory that stays.
        unsafe { self.0.countClasses().max(0) as u32 }
    }

    fn id(&self, i: u32) -> Option<String> {
        // SAFETY: as above.
        unsafe { self.class(i) }.map(|c| hex(&c.cid.map(|b| b as u8)))
    }

    fn create(&self, id: &str) -> Result<Arc<dyn Inside>, String> {
        let raw = unhex(id).filter(|v| v.len() == 16).ok_or("not a VST3 id")?;
        let no = || "the plug-in does not start".to_string();
        // SAFETY: in the order VST3 asks, on the main thread.
        unsafe {
            let make = |cid: *const c_char, iid: *const c_char| {
                let mut o: *mut c_void = std::ptr::null_mut();
                (self.0.createInstance(cid, iid, &mut o) == kResultOk).then_some(o).filter(|o| !o.is_null())
            };
            let me = self.1.to_com_ptr::<FUnknown>().ok_or_else(no)?;
            let c = make(raw.as_ptr() as *const c_char, IComponent::IID.as_ptr() as *const c_char).ok_or_else(|| format!("no plug-in {id}"))?;
            let c = ComPtr::from_raw(c as *mut IComponent).ok_or_else(no)?;
            if c.initialize(me.as_ptr()) != kResultOk {
                return Err(no());
            }
            let sound = c.cast::<IAudioProcessor>().ok_or_else(no)?;
            // Its other half: the same object, or one of its own.
            let mut apart = false;
            let mut knobs = c.cast::<IEditController>();
            if knobs.is_none() {
                let mut cid: TUID = [0; 16];
                if c.getControllerClassId(&mut cid) == kResultOk {
                    knobs = make(cid.as_ptr(), IEditController::IID.as_ptr() as *const c_char).and_then(|k| ComPtr::from_raw(k as *mut IEditController)).filter(|k| k.initialize(me.as_ptr()) == kResultOk);
                    apart = knobs.is_some();
                }
            }
            if let Some(k) = &knobs {
                if let Some(h) = self.1.as_com_ref::<IComponentHandler>() {
                    k.setComponentHandler(h.as_ptr());
                }
                if apart {
                    if let (Some(a), Some(b)) = (c.cast::<IConnectionPoint>(), k.cast::<IConnectionPoint>()) {
                        a.connect(b.as_ptr());
                        b.connect(a.as_ptr());
                    }
                    let b = bytes(&[]);
                    if c.getState(stream(&b)) == kResultOk {
                        b.at.set(0);
                        k.setComponentState(stream(&b));
                    }
                }
            }
            let mut l = Loaded { c, sound, knobs, apart, card: self.card(&raw), id: id.into(), steps: HashMap::new(), _host: self.1.clone() };
            l.steps = l.infos().iter().filter(|i| i.stepCount > 0).map(|i| (i.id, i.stepCount as f64)).collect();
            l.wire();
            Ok(Arc::new(l))
        }
    }
}

/* ── a loaded plug-in ───────────────────────────────────────── */

/// The component last: some count who still holds its other faces.
struct Loaded {
    knobs: Option<ComPtr<IEditController>>,
    sound: ComPtr<IAudioProcessor>,
    c: ComPtr<IComponent>,
    /// Its knobs are another object, to be told of a new state.
    apart: bool,
    card: Card,
    id: String,
    /// How many steps those with steps have.
    steps: HashMap<u32, f64>,
    _host: ComWrapper<Host>,
}

// SAFETY: VST3 says which thread may call what, and `run` keeps to it.
unsafe impl Send for Loaded {}
unsafe impl Sync for Loaded {}

impl Loaded {
    unsafe fn buses(&self, d: BusDirection) -> Vec<u32> {
        (0..self.c.getBusCount(AUDIO, d))
            .map(|i| {
                let mut b: BusInfo = std::mem::zeroed();
                if self.c.getBusInfo(AUDIO, d, i, &mut b) == kResultOk { b.channelCount.clamp(0, 64) as u32 } else { 0 }
            })
            .collect()
    }

    /// Asks for stereo everywhere, which most take, and turns on the first
    /// output, the first two inputs and the notes.
    unsafe fn wire(&self) {
        let of = |d| {
            (0..self.c.getBusCount(AUDIO, d))
                .map(|i| {
                    let mut a: SpeakerArrangement = 0;
                    self.sound.getBusArrangement(d, i, &mut a);
                    a
                })
                .collect::<Vec<_>>()
        };
        let (mut i, mut o) = (of(IN), of(OUT));
        let had = (i.clone(), o.clone());
        i.iter_mut().take(2).chain(o.iter_mut().take(1)).for_each(|a| *a = SpeakerArr::kStereo);
        if (&i, &o) != (&had.0, &had.1) {
            let set = |i: &mut Vec<_>, o: &mut Vec<_>| self.sound.setBusArrangements(i.as_mut_ptr(), i.len() as i32, o.as_mut_ptr(), o.len() as i32);
            if set(&mut i, &mut o) != kResultTrue {
                let (mut i, mut o) = had;
                set(&mut i, &mut o);
            }
        }
        for (d, most) in [(IN, 2), (OUT, 1)] {
            for k in 0..self.c.getBusCount(AUDIO, d) {
                self.c.activateBus(AUDIO, d, k, (k < most) as TBool);
            }
        }
        if self.c.getBusCount(NOTES, IN) > 0 {
            self.c.activateBus(NOTES, IN, 0, 1);
        }
    }

    fn infos(&self) -> Vec<ParameterInfo> {
        let Some(k) = &self.knobs else { return Vec::new() };
        let not = (ParameterInfo_::ParameterFlags_::kIsReadOnly | ParameterInfo_::ParameterFlags_::kIsHidden | ParameterInfo_::ParameterFlags_::kIsBypass) as i32;
        let must = ParameterInfo_::ParameterFlags_::kCanAutomate as i32;
        // SAFETY: zeroes are a valid info, and the plug-in fills it.
        unsafe {
            (0..k.getParameterCount())
                .filter_map(|i| {
                    let mut p: ParameterInfo = std::mem::zeroed();
                    // Many turn every MIDI control into one that no line can
                    // move: not worth a knob.
                    (k.getParameterInfo(i, &mut p) == kResultOk && p.flags & not == 0 && p.flags & must != 0).then_some(p)
                })
                .collect()
        }
    }

    fn write(&self, id: u32, x: f64) -> Option<String> {
        let mut s: String128 = [0; 128];
        // SAFETY: a buffer of the size it expects.
        let ok = unsafe { self.knobs.as_ref()?.getParamStringByValue(id, x, &mut s) } == kResultOk;
        ok.then(|| wide(&s)).filter(|s| !s.is_empty())
    }
}

/// Studio's value, from 0 to 1.
fn inner(steps: &HashMap<u32, f64>, id: u32, v: f64) -> f64 {
    (v / steps.get(&id).copied().unwrap_or(1.0)).clamp(0.0, 1.0)
}

impl Inside for Loaded {
    fn about(&self) -> Plugin {
        let params = self
            .infos()
            .iter()
            .map(|p| {
                let n = p.stepCount.max(0) as f64;
                let max = n.max(1.0);
                let mut choices = Vec::new();
                if (1.0..64.0).contains(&n) {
                    choices = (0..=p.stepCount).map(|k| self.write(p.id, k as f64 / n).unwrap_or_default()).collect();
                    // Names worth a list: not those of plain numbers.
                    if choices.iter().any(|c| c.is_empty()) || choices.iter().all(|c| c.trim_end_matches(char::is_alphabetic).trim().parse::<f64>().is_ok()) {
                        choices.clear();
                    }
                }
                Param { id: p.id, name: wide(&p.title), module: String::new(), min: 0.0, max, default: p.defaultNormalizedValue * max, stepped: n > 0.0, automatable: true, choices }
            })
            .collect();
        // SAFETY: on the main thread.
        let (ins, outs, notes) = unsafe { (self.buses(IN), self.buses(OUT), self.c.getBusCount(NOTES, IN) > 0) };
        Plugin {
            id: self.id.clone(),
            name: self.card.name.clone(),
            vendor: self.card.vendor.clone(),
            features: self.card.what.iter().map(|w| w.to_lowercase()).collect(),
            ins: ins.first().copied().unwrap_or(0),
            outs: outs.first().copied().unwrap_or(0),
            side: ins.len() > 1,
            notes,
            window: false,
            params,
        }
    }

    fn values(&self) -> Vec<(u32, f64)> {
        let Some(k) = &self.knobs else { return Vec::new() };
        // SAFETY: on the main thread.
        self.infos().iter().map(|p| (p.id, unsafe { k.getParamNormalized(p.id) } * self.steps.get(&p.id).copied().unwrap_or(1.0))).collect()
    }

    fn text(&self, id: u32, v: f64) -> Option<String> {
        let s = self.write(id, inner(&self.steps, id, v))?;
        let unit = self.infos().iter().find(|p| p.id == id).map(|p| wide(&p.units)).unwrap_or_default();
        // Some write the unit themselves.
        Some(if unit.is_empty() || s.ends_with(&unit) || s.parse::<f64>().is_err() { s } else { format!("{s} {unit}") })
    }

    /// The state of its sound, its length first, then that of its knobs.
    fn state(&self) -> Option<Vec<u8>> {
        let (a, b) = (bytes(&[]), bytes(&[]));
        // SAFETY: streams of ours, that outlive the calls.
        unsafe {
            if self.c.getState(stream(&a)) != kResultOk {
                return None;
            }
            if let Some(k) = &self.knobs {
                k.getState(stream(&b));
            }
        }
        let (a, b) = (a.data.borrow(), b.data.borrow());
        Some([&(a.len() as u32).to_le_bytes()[..], &a, &b].concat())
    }

    fn set_state(&self, v: &[u8]) -> bool {
        let Some((n, v)) = v.split_first_chunk::<4>() else { return false };
        let Some((a, b)) = v.split_at_checked(u32::from_le_bytes(*n) as usize) else { return false };
        // SAFETY: as above.
        unsafe {
            let ok = self.c.setState(stream(&bytes(a))) == kResultOk;
            if let Some(k) = &self.knobs {
                if self.apart {
                    k.setComponentState(stream(&bytes(a)));
                }
                if !b.is_empty() {
                    k.setState(stream(&bytes(b)));
                }
            }
            ok
        }
    }

    fn activate(&self, rate: f64) -> bool {
        RATE.store(rate.to_bits(), Ordering::Relaxed);
        let mut s = ProcessSetup { processMode: ProcessModes_::kRealtime as i32, symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32, maxSamplesPerBlock: BLOCK as i32, sampleRate: rate };
        // SAFETY: on the main thread, not active yet. Some that work well
        // answer that they do not know the second call.
        unsafe { self.sound.setupProcessing(&mut s) == kResultOk && [kResultOk, kNotImplemented].contains(&self.c.setActive(1)) }
    }

    fn deactivate(&self) {
        // SAFETY: on the main thread, its audio thread gone.
        unsafe { self.c.setActive(0) };
    }

    fn latency(&self) -> u32 {
        // SAFETY: as above.
        unsafe { self.sound.getLatencySamples() }
    }

    fn destroy(&self) {
        // SAFETY: only looked at, never activated.
        unsafe {
            if let Some(k) = self.knobs.as_ref().filter(|_| self.apart) {
                k.terminate();
            }
            self.c.terminate();
        }
    }

    fn sound(&self) -> Box<dyn Sound> {
        // SAFETY: the buses do not change while it is active.
        let (mut ins, mut outs) = unsafe { (Wires::new(&self.buses(IN)), Wires::new(&self.buses(OUT))) };
        let buffers = |w: &mut Wires| w.pointers.iter_mut().map(|p| AudioBusBuffers { numChannels: p.len() as i32, silenceFlags: 0, __field0: AudioBusBuffers__type0 { channelBuffers32: p.as_mut_ptr() } }).collect();
        Box::new(Voice {
            p: self.sound.clone(),
            ib: buffers(&mut ins),
            ob: buffers(&mut outs),
            ins,
            outs,
            steps: self.steps.clone(),
            turned: ComWrapper::new(Changes::new(EVENTS)),
            moved: ComWrapper::new(Changes::new(EVENTS)),
            notes: ComWrapper::new(Notes(UnsafeCell::new(Vec::with_capacity(EVENTS * 2)))),
            played: ComWrapper::new(Notes(UnsafeCell::new(Vec::with_capacity(EVENTS)))),
            held: Vec::with_capacity(EVENTS),
        })
    }
}

/* ── playing ────────────────────────────────────────────────── */

/// The values that move in a block: a queue each, made once.
struct Changes {
    queues: Vec<ComWrapper<Queue>>,
    used: Cell<usize>,
}

/// One value: where it stands from a frame on. Only the last counts: Studio
/// sends one for a block.
#[derive(Default)]
struct Queue {
    id: Cell<ParamID>,
    point: Cell<Option<(i32, f64)>>,
}

impl Class for Queue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for Queue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id.get()
    }
    unsafe fn getPointCount(&self) -> int32 {
        self.point.get().is_some() as int32
    }
    unsafe fn getPoint(&self, i: int32, at: *mut int32, v: *mut ParamValue) -> tresult {
        match self.point.get().filter(|_| i == 0) {
            Some(p) => {
                (*at, *v) = p;
                kResultOk
            }
            None => kInvalidArgument,
        }
    }
    unsafe fn addPoint(&self, at: int32, v: ParamValue, i: *mut int32) -> tresult {
        self.point.set(Some((at, v)));
        if !i.is_null() {
            *i = 0;
        }
        kResultOk
    }
}

impl Changes {
    fn new(n: usize) -> Changes {
        Changes { queues: (0..n).map(|_| ComWrapper::new(Queue::default())).collect(), used: Cell::new(0) }
    }

    fn queue(&self, id: ParamID) -> Option<usize> {
        let n = self.used.get();
        if let Some(i) = self.queues[..n].iter().position(|q| q.id.get() == id) {
            return Some(i);
        }
        let q = self.queues.get(n)?;
        q.id.set(id);
        q.point.set(None);
        self.used.set(n + 1);
        Some(n)
    }

    /// Lent to the plug-in for a block.
    fn lend(&self, i: usize) -> *mut IParamValueQueue {
        self.queues[..self.used.get()].get(i).and_then(|q| q.as_com_ref::<IParamValueQueue>()).map_or(std::ptr::null_mut(), |p| p.as_ptr())
    }
}

impl Class for Changes {
    type Interfaces = (IParameterChanges,);
}

impl IParameterChangesTrait for Changes {
    unsafe fn getParameterCount(&self) -> int32 {
        self.used.get() as int32
    }
    unsafe fn getParameterData(&self, i: int32) -> *mut IParamValueQueue {
        self.lend(i.max(0) as usize)
    }
    unsafe fn addParameterData(&self, id: *const ParamID, at: *mut int32) -> *mut IParamValueQueue {
        let Some(i) = self.queue(*id) else { return std::ptr::null_mut() };
        if !at.is_null() {
            *at = i as int32;
        }
        self.lend(i)
    }
}

struct Notes(UnsafeCell<Vec<Event>>);

impl Class for Notes {
    type Interfaces = (IEventList,);
}

impl Notes {
    #[allow(clippy::mut_from_ref)]
    fn list(&self) -> &mut Vec<Event> {
        // SAFETY: only the audio thread has it, one call at a time.
        unsafe { &mut *self.0.get() }
    }
}

impl IEventListTrait for Notes {
    unsafe fn getEventCount(&self) -> int32 {
        self.list().len() as int32
    }
    unsafe fn getEvent(&self, i: int32, e: *mut Event) -> tresult {
        match self.list().get(i.max(0) as usize) {
            Some(x) => {
                std::ptr::copy_nonoverlapping(x, e, 1);
                kResultOk
            }
            None => kInvalidArgument,
        }
    }
    unsafe fn addEvent(&self, e: *mut Event) -> tresult {
        let l = self.list();
        if l.len() == l.capacity() {
            return kResultFalse;
        }
        l.push(std::ptr::read(e));
        kResultOk
    }
}

/// The audio side.
struct Voice {
    p: ComPtr<IAudioProcessor>,
    ins: Wires,
    outs: Wires,
    ib: Vec<AudioBusBuffers>,
    ob: Vec<AudioBusBuffers>,
    steps: HashMap<u32, f64>,
    turned: ComWrapper<Changes>,
    /// What it moves itself.
    moved: ComWrapper<Changes>,
    notes: ComWrapper<Notes>,
    played: ComWrapper<Notes>,
    /// The keys that are down, to let go of when playback jumps.
    held: Vec<(i32, i16)>,
}

fn event(time: i32, what: Event_::EventTypes, x: Event__type0) -> Event {
    // SAFETY: numbers and pointers, all of them zero.
    let mut e: Event = unsafe { std::mem::zeroed() };
    (e.sampleOffset, e.r#type, e.__field0) = (time, what as u16, x);
    e
}

fn off(time: i32, id: i32, pitch: i16) -> Event {
    event(time, Event_::EventTypes_::kNoteOffEvent, Event__type0 { noteOff: NoteOffEvent { channel: 0, pitch, velocity: 0.0, noteId: id, tuning: 0.0 } })
}

impl Sound for Voice {
    fn start(&mut self) -> bool {
        // SAFETY: the plug-in is active. Many do not know the call: they play.
        unsafe { self.p.setProcessing(1) };
        true
    }

    fn stop(&mut self) {
        // SAFETY: as above.
        unsafe { self.p.setProcessing(0) };
    }

    fn block(&mut self, g: &mut Block, n: usize, time: i64) -> bool {
        let list = self.notes.list();
        list.clear();
        self.played.list().clear();
        self.turned.used.set(0);
        self.moved.used.set(0);
        for e in &g.event[..g.events as usize] {
            let at = e.time.min(n as u32 - 1) as i32;
            match e.what {
                NOTE_ON => {
                    if self.held.len() < self.held.capacity() {
                        self.held.push((e.id as i32, e.key as i16));
                    }
                    list.push(event(at, Event_::EventTypes_::kNoteOnEvent, Event__type0 { noteOn: NoteOnEvent { channel: 0, pitch: e.key as i16, tuning: 0.0, velocity: e.value as f32, length: 0, noteId: e.id as i32 } }));
                }
                // It follows its note at once, and is a part of it here.
                TUNE => {
                    if let Some(x) = list.last_mut().filter(|x| x.r#type == Event_::EventTypes_::kNoteOnEvent as u16) {
                        x.__field0.noteOn.tuning = e.value as f32 * 100.0;
                    }
                }
                NOTE_OFF => {
                    self.held.retain(|h| h.0 != e.id as i32);
                    list.push(off(at, e.id as i32, e.key as i16));
                }
                PARAM => {
                    if let Some(i) = self.turned.queue(e.id) {
                        self.turned.queues[i].point.set(Some((at, inner(&self.steps, e.id, e.value))));
                    }
                }
                _ => {
                    // SAFETY: allowed on this thread; it empties its tails.
                    unsafe {
                        self.p.setProcessing(0);
                        self.p.setProcessing(1);
                    }
                    self.held.drain(..).for_each(|(id, key)| list.push(off(0, id, key)));
                }
            }
        }
        self.ins.take(g, n);
        // SAFETY: numbers, all of them zero.
        let mut place: ProcessContext = unsafe { std::mem::zeroed() };
        use ProcessContext_::StatesAndFlags_::*;
        place.state = (kTempoValid | kProjectTimeMusicValid | kBarPositionValid | kTimeSigValid | kContTimeValid) as u32 | if g.playing != 0 { kPlaying as u32 } else { 0 };
        let rate = f64::from_bits(RATE.load(Ordering::Relaxed));
        (place.sampleRate, place.tempo) = (rate, g.tempo);
        (place.projectTimeMusic, place.barPositionMusic) = (g.beat, (g.beat / 4.0).floor() * 4.0);
        place.projectTimeSamples = (g.beat * 60.0 / g.tempo.max(1.0) * rate) as i64;
        place.continousTimeSamples = time;
        (place.timeSigNumerator, place.timeSigDenominator) = (4, 4);
        fn lent<C: Class, I: Interface>(w: &ComWrapper<C>) -> *mut I {
            w.as_com_ref::<I>().map_or(std::ptr::null_mut(), |p| p.as_ptr())
        }
        let mut data = ProcessData {
            processMode: ProcessModes_::kRealtime as i32,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            numSamples: n as i32,
            numInputs: self.ib.len() as i32,
            numOutputs: self.ob.len() as i32,
            inputs: self.ib.as_mut_ptr(),
            outputs: self.ob.as_mut_ptr(),
            inputParameterChanges: lent(&self.turned),
            outputParameterChanges: lent(&self.moved),
            inputEvents: lent(&self.notes),
            outputEvents: lent(&self.played),
            processContext: &mut place,
        };
        // SAFETY: everything it points to outlives the call.
        let ok = unsafe { self.p.process(&mut data) } == kResultOk;
        if ok {
            self.outs.give(g, n);
        }
        ok
    }
}


