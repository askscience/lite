//! eSpeak NG through its C API, linked statically into this binary, with
//! its data (`espeak-ng-data`: phonemes, voices and Lite's dictionaries)
//! found by [`crate::paths::espeak_data`].
//!
//! eSpeak NG keeps global state, so one lock serializes every call; a
//! sentence takes milliseconds on a laptop and about 0.15 s on the netbook.
//! The sound is 16-bit mono at [`Espeak::rate`] (22050 Hz).

use std::ffi::{c_char, c_int, c_short, c_uint, c_void, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

const ENOUTPUT_MODE_SYNCHRONOUS: c_int = 0x0001;
const POS_CHARACTER: c_int = 1;
const ESPEAK_CHARS_UTF8: c_uint = 1;
const ESPEAK_RATE: c_int = 1;
const ESPEAK_PITCH: c_int = 3;
const RATE_NORMAL: f32 = 175.0;
/// espeak_TextToPhonemes: IPA, no separator between phonemes (Piper's mode).
const PHONEMES_IPA: c_int = 0x02;

type Callback = unsafe extern "C" fn(*mut c_short, c_int, *mut c_void) -> c_int;

extern "C" {
    fn espeak_ng_InitializePath(path: *const c_char);
    fn espeak_ng_Initialize(context: *mut c_void) -> c_int;
    fn espeak_ng_InitializeOutput(mode: c_int, buffer_ms: c_int, device: *const c_char) -> c_int;
    fn espeak_ng_GetSampleRate() -> c_int;
    fn espeak_ng_SetVoiceByName(name: *const c_char) -> c_int;
    fn espeak_ng_SetParameter(param: c_int, value: c_int, relative: c_int) -> c_int;
    fn espeak_SetSynthCallback(cb: Callback);
    fn espeak_TextToPhonemes(textptr: *mut *const c_void, textmode: c_int, phonememode: c_int) -> *const c_char;
    fn espeak_ng_Synthesize(text: *const c_void, size: usize, position: c_uint, position_type: c_int, end_position: c_uint, flags: c_uint, unique_identifier: *mut c_uint, user_data: *mut c_void) -> c_int;
}

struct State {
    ready: bool,
    rate: u32,
    voice: String,
}

static ENGINE: Mutex<State> = Mutex::new(State { ready: false, rate: 22_050, voice: String::new() });
/// What the callback collects during one synthesis (under `ENGINE`'s lock).
static OUT: Mutex<Vec<i16>> = Mutex::new(Vec::new());
static STOP: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn collect(wav: *mut c_short, n: c_int, _events: *mut c_void) -> c_int {
    if !wav.is_null() && n > 0 {
        // SAFETY: eSpeak NG gives `n` samples at `wav` for the duration of the call.
        let s = unsafe { std::slice::from_raw_parts(wav, n as usize) };
        if let Ok(mut o) = OUT.lock() {
            o.extend_from_slice(s);
        }
    }
    // Non-zero asks eSpeak NG to stop.
    STOP.load(Ordering::Relaxed) as c_int
}

/// The engine, initialized on first use.
pub struct Espeak;

impl Espeak {
    /// Is the data there?
    pub fn available() -> bool {
        crate::paths::espeak_data().is_some()
    }

    /// Samples per second of what [`Espeak::synth`] gives.
    pub fn rate() -> u32 {
        ENGINE.lock().map(|s| s.rate).unwrap_or(22_050)
    }

    /// Asks a running synthesis to stop (from another thread).
    pub fn stop() {
        STOP.store(true, Ordering::Relaxed);
    }

    /// Speaks `text` in `voice` (`it`, `en-us`) at `speed` (1.0 normal) and
    /// `pitch` (0-99); the samples and their rate.
    pub fn synth(text: &str, voice: &str, speed: f32, pitch: u8) -> Result<(Vec<i16>, u32), String> {
        let mut st = ENGINE.lock().map_err(|_| "eSpeak NG lock")?;
        ready(&mut st, voice)?;
        let wpm = (RATE_NORMAL * speed.clamp(0.5, 2.5)).round() as c_int;
        // SAFETY: plain parameter setters.
        unsafe {
            espeak_ng_SetParameter(ESPEAK_RATE, wpm.clamp(80, 450), 0);
            espeak_ng_SetParameter(ESPEAK_PITCH, pitch.min(99) as c_int, 0);
        }
        OUT.lock().map_err(|_| "lock")?.clear();
        STOP.store(false, Ordering::Relaxed);
        let t = CString::new(text.replace('\0', " ")).map_err(|_| "bad text")?;
        let bytes = t.as_bytes_with_nul();
        // SAFETY: the text is valid UTF-8 with its NUL; synchronous mode returns when done.
        let r = unsafe { espeak_ng_Synthesize(bytes.as_ptr() as *const c_void, bytes.len(), 0, POS_CHARACTER, 0, ESPEAK_CHARS_UTF8, std::ptr::null_mut(), std::ptr::null_mut()) };
        let samples = std::mem::take(&mut *OUT.lock().map_err(|_| "lock")?);
        if r != 0 && !STOP.load(Ordering::Relaxed) {
            return Err(format!("eSpeak NG synthesis ({r:#x})"));
        }
        Ok((samples, st.rate))
    }

    /// `text` as IPA phonemes, clause by clause, the way Piper's voices were
    /// trained (eSpeak NG's `espeak_TextToPhonemes`, the punctuation that
    /// ended each clause read from the text it consumed).
    pub fn ipa(text: &str, voice: &str) -> Result<Vec<crate::piper::Clause>, String> {
        let mut st = ENGINE.lock().map_err(|_| "eSpeak NG lock")?;
        ready(&mut st, voice)?;
        let t = CString::new(text.replace('\0', " ")).map_err(|_| "bad text")?;
        let bytes = t.as_bytes();
        let start = t.as_ptr() as usize;
        let mut ptr = t.as_ptr() as *const c_void;
        let mut out = Vec::new();
        let mut from = 0usize;
        while !ptr.is_null() {
            // SAFETY: `ptr` points into `t`, NUL-terminated and alive; eSpeak NG
            // advances it past one clause or sets it to NULL at the end.
            let ph = unsafe { espeak_TextToPhonemes(&mut ptr, ESPEAK_CHARS_UTF8 as c_int, PHONEMES_IPA) };
            let mut to = if ptr.is_null() { bytes.len() } else { (ptr as usize).saturating_sub(start).min(bytes.len()) };
            if !ptr.is_null() {
                // eSpeak NG has read one character of the next clause already.
                while to > from && (bytes[to - 1] & 0xc0) == 0x80 {
                    to -= 1;
                }
                to = to.saturating_sub(1).max(from);
            }
            let consumed = String::from_utf8_lossy(&bytes[from.min(to)..to]);
            from = to;
            let phonemes = if ph.is_null() {
                String::new()
            } else {
                // SAFETY: eSpeak NG returns a NUL-terminated string it owns until the next call.
                unsafe { std::ffi::CStr::from_ptr(ph) }.to_string_lossy().into_owned()
            };
            out.push(crate::piper::Clause { phonemes, end: clause_end(&consumed) });
            if ptr.is_null() || to >= bytes.len() {
                break;
            }
        }
        if let Some(last) = out.last_mut() {
            // The text's last clause ends the sentence even without a stop.
            if !matches!(last.end, Some('.' | '?' | '!')) {
                last.end = None;
            }
        }
        Ok(out)
    }
}

/// Starts eSpeak NG on first use and sets `voice` (under `ENGINE`'s lock).
fn ready(st: &mut State, voice: &str) -> Result<(), String> {
    if !st.ready {
        let data = crate::paths::espeak_data().ok_or("eSpeak NG data not found")?;
        // eSpeak NG wants the folder that contains `espeak-ng-data`.
        let parent = data.parent().unwrap_or(&data);
        let c = CString::new(parent.as_os_str().as_encoded_bytes()).map_err(|_| "bad path")?;
        // SAFETY: plain C calls with valid strings; NULL context and device are allowed.
        unsafe {
            espeak_ng_InitializePath(c.as_ptr());
            let r = espeak_ng_Initialize(std::ptr::null_mut());
            if r != 0 {
                return Err(format!("eSpeak NG did not start ({r:#x})"));
            }
            let r = espeak_ng_InitializeOutput(ENOUTPUT_MODE_SYNCHRONOUS, 0, std::ptr::null());
            if r != 0 {
                return Err(format!("eSpeak NG output ({r:#x})"));
            }
            espeak_SetSynthCallback(collect);
            st.rate = espeak_ng_GetSampleRate().max(8000) as u32;
        }
        st.ready = true;
    }
    if st.voice != voice {
        let v = CString::new(voice).map_err(|_| "bad voice")?;
        // SAFETY: a valid C string.
        let r = unsafe { espeak_ng_SetVoiceByName(v.as_ptr()) };
        if r != 0 {
            return Err(format!("no eSpeak NG voice {voice}"));
        }
        st.voice = voice.to_string();
    }
    Ok(())
}

/// The clause's end in the text eSpeak NG consumed: its last punctuation.
fn clause_end(consumed: &str) -> Option<char> {
    match consumed.trim_end().chars().last()? {
        '.' | '…' | '。' => Some('.'),
        '?' | '¿' | '\u{37e}' => Some('?'),
        '!' | '¡' => Some('!'),
        ',' | '،' | '、' => Some(','),
        ':' => Some(':'),
        ';' => Some(';'),
        _ => None,
    }
}
