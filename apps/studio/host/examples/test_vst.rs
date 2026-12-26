//! A VST3 plug-in for the tests, all in one object: it turns its input up or
//! down, and adds a steady value for each key that is down: pitch, with its
//! tuning, times strength.

use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_void};

use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{uid, Class, ComRef, ComWrapper};

const ID: TUID = uid(0x4C697465, 0x54657374, 0x56535433, 0x00000001);

fn narrow(s: &str, to: &mut [c_char]) {
    to.iter_mut().zip(s.bytes().chain([0])).for_each(|(a, b)| *a = b as c_char);
}
fn wide(s: &str, to: &mut [TChar]) {
    to.iter_mut().zip(s.encode_utf16().chain([0])).for_each(|(a, b)| *a = b as TChar);
}

struct Test {
    gain: Cell<f64>,
    mode: Cell<f64>,
    keys: RefCell<Vec<(i32, f64)>>,
}

impl Class for Test {
    type Interfaces = (IComponent, IAudioProcessor, IEditController);
}

impl IPluginBaseTrait for Test {
    unsafe fn initialize(&self, host: *mut FUnknown) -> tresult {
        // Its host has a name, and gives messages.
        let Some(h) = ComRef::from_raw(host).and_then(|h| h.cast::<IHostApplication>()) else { return kResultFalse };
        let (mut cid, mut iid, mut o) = (IMessage_iid, IMessage_iid, std::ptr::null_mut());
        if h.createInstance(&mut cid, &mut iid, &mut o) != kResultOk {
            return kResultFalse;
        }
        let m = vst3::ComPtr::from_raw(o as *mut IMessage).unwrap();
        m.setMessageID(c"hello".as_ptr());
        let a = ComRef::from_raw(m.getAttributes()).unwrap();
        let mut x = 0;
        a.setInt(c"n".as_ptr(), 5);
        a.getInt(c"n".as_ptr(), &mut x);
        if x == 5 { kResultOk } else { kResultFalse }
    }
    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}

impl IComponentTrait for Test {
    unsafe fn getControllerClassId(&self, _: *mut TUID) -> tresult {
        kNotImplemented
    }
    unsafe fn setIoMode(&self, _: IoMode) -> tresult {
        kResultOk
    }
    unsafe fn getBusCount(&self, _: MediaType, dir: BusDirection) -> i32 {
        // One of sound each way, one of notes in.
        (dir == BusDirections_::kInput as BusDirection || dir == BusDirections_::kOutput as BusDirection) as i32
    }
    unsafe fn getBusInfo(&self, _: MediaType, _: BusDirection, _: i32, b: *mut BusInfo) -> tresult {
        (*b).channelCount = 2;
        kResultOk
    }
    unsafe fn getRoutingInfo(&self, _: *mut RoutingInfo, _: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }
    unsafe fn activateBus(&self, _: MediaType, _: BusDirection, _: i32, _: TBool) -> tresult {
        kResultOk
    }
    unsafe fn setActive(&self, _: TBool) -> tresult {
        kResultOk
    }
    unsafe fn setState(&self, s: *mut IBStream) -> tresult {
        let mut b = [0u8; 8];
        let mut n = 0;
        ComRef::from_raw(s).unwrap().read(b.as_mut_ptr() as *mut c_void, 8, &mut n);
        if n != 8 {
            return kResultFalse;
        }
        self.gain.set(f64::from_le_bytes(b));
        kResultOk
    }
    unsafe fn getState(&self, s: *mut IBStream) -> tresult {
        let mut b = self.gain.get().to_le_bytes();
        ComRef::from_raw(s).unwrap().write(b.as_mut_ptr() as *mut c_void, 8, std::ptr::null_mut())
    }
}

impl IAudioProcessorTrait for Test {
    unsafe fn setBusArrangements(&self, _: *mut SpeakerArrangement, _: i32, _: *mut SpeakerArrangement, _: i32) -> tresult {
        kResultTrue
    }
    unsafe fn getBusArrangement(&self, _: BusDirection, _: i32, a: *mut SpeakerArrangement) -> tresult {
        *a = SpeakerArr::kStereo;
        kResultOk
    }
    unsafe fn canProcessSampleSize(&self, _: i32) -> tresult {
        kResultOk
    }
    unsafe fn getLatencySamples(&self) -> u32 {
        33
    }
    unsafe fn setupProcessing(&self, _: *mut ProcessSetup) -> tresult {
        kResultOk
    }
    unsafe fn setProcessing(&self, _: TBool) -> tresult {
        kNotImplemented
    }
    unsafe fn process(&self, d: *mut ProcessData) -> tresult {
        let d = &*d;
        let turned = ComRef::from_raw(d.inputParameterChanges).unwrap();
        for i in 0..turned.getParameterCount() {
            let q = ComRef::from_raw(turned.getParameterData(i)).unwrap();
            let (mut at, mut v) = (0, 0.0);
            q.getPoint(q.getPointCount() - 1, &mut at, &mut v);
            if q.getParameterId() == 7 { &self.gain } else { &self.mode }.set(v);
        }
        let notes = ComRef::from_raw(d.inputEvents).unwrap();
        let mut keys = self.keys.borrow_mut();
        for i in 0..notes.getEventCount() {
            let mut e: Event = std::mem::zeroed();
            notes.getEvent(i, &mut e);
            if e.r#type == Event_::EventTypes_::kNoteOnEvent as u16 {
                let n = e.__field0.noteOn;
                keys.push((n.noteId, (n.pitch as f64 + n.tuning as f64 / 100.0) / 1000.0 * n.velocity as f64));
            } else {
                keys.retain(|k| k.0 != e.__field0.noteOff.noteId);
            }
        }
        let tone: f64 = keys.iter().map(|k| k.1).sum();
        for c in 0..2 {
            let (i, o) = (*(*d.inputs).__field0.channelBuffers32.add(c), *(*d.outputs).__field0.channelBuffers32.add(c));
            for k in 0..d.numSamples as usize {
                *o.add(k) = ((*i.add(k) as f64 + tone) * self.gain.get()) as f32;
            }
        }
        kResultOk
    }
    unsafe fn getTailSamples(&self) -> u32 {
        0
    }
}

impl IEditControllerTrait for Test {
    unsafe fn setComponentState(&self, _: *mut IBStream) -> tresult {
        kResultOk
    }
    unsafe fn setState(&self, _: *mut IBStream) -> tresult {
        kResultOk
    }
    unsafe fn getState(&self, _: *mut IBStream) -> tresult {
        kResultOk
    }
    unsafe fn getParameterCount(&self) -> i32 {
        3
    }
    unsafe fn getParameterInfo(&self, i: i32, p: *mut ParameterInfo) -> tresult {
        let p = &mut *p;
        // The last is one no line can move.
        (p.id, p.stepCount, p.defaultNormalizedValue, p.flags) = [(7, 0, 0.5, 1), (9, 2, 0.0, 1), (11, 0, 0.0, 0)][i as usize];
        wide(["Gain", "Mode", "MIDI CC"][i as usize], &mut p.title);
        wide(["%", "", ""][i as usize], &mut p.units);
        kResultOk
    }
    unsafe fn getParamStringByValue(&self, id: u32, v: f64, s: *mut String128) -> tresult {
        wide(&if id == 9 { ["Low", "Mid", "High"][(v * 2.0).round() as usize].to_string() } else { format!("{:.0}", v * 100.0) }, &mut *s);
        kResultOk
    }
    unsafe fn getParamValueByString(&self, _: u32, _: *mut TChar, _: *mut f64) -> tresult {
        kNotImplemented
    }
    unsafe fn normalizedParamToPlain(&self, _: u32, v: f64) -> f64 {
        v
    }
    unsafe fn plainParamToNormalized(&self, _: u32, v: f64) -> f64 {
        v
    }
    unsafe fn getParamNormalized(&self, id: u32) -> f64 {
        if id == 7 { &self.gain } else { &self.mode }.get()
    }
    unsafe fn setParamNormalized(&self, _: u32, _: f64) -> tresult {
        kResultOk
    }
    unsafe fn setComponentHandler(&self, _: *mut IComponentHandler) -> tresult {
        kResultOk
    }
    unsafe fn createView(&self, _: *const c_char) -> *mut IPlugView {
        std::ptr::null_mut()
    }
}

struct Factory;

impl Class for Factory {
    type Interfaces = (IPluginFactory2,);
}

impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, i: *mut PFactoryInfo) -> tresult {
        narrow("Lite", &mut (*i).vendor);
        kResultOk
    }
    unsafe fn countClasses(&self) -> i32 {
        2
    }
    unsafe fn getClassInfo(&self, i: i32, c: *mut PClassInfo) -> tresult {
        (*c).cid = ID;
        narrow(["Something Else", "Audio Module Class"][i as usize], &mut (*c).category);
        narrow("Test", &mut (*c).name);
        kResultOk
    }
    unsafe fn createInstance(&self, _: FIDString, iid: FIDString, o: *mut *mut c_void) -> tresult {
        let t = ComWrapper::new(Test { gain: Cell::new(0.5), mode: Cell::new(0.0), keys: Default::default() }).to_com_ptr::<FUnknown>().unwrap();
        let p = t.as_ptr();
        ((*(*p).vtbl).queryInterface)(p, iid as *mut TUID, o)
    }
}

impl IPluginFactory2Trait for Factory {
    unsafe fn getClassInfo2(&self, _: i32, c: *mut PClassInfo2) -> tresult {
        narrow("Instrument|Synth", &mut (*c).subCategories);
        kResultOk
    }
}

#[no_mangle]
extern "system" fn ModuleEntry(_: *mut c_void) -> bool {
    true
}

#[no_mangle]
extern "system" fn GetPluginFactory() -> *mut IPluginFactory {
    ComWrapper::new(Factory).to_com_ptr::<IPluginFactory>().unwrap().into_raw()
}
