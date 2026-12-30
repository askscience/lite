//! Vosk (Kaldi) through its C API, linked statically into this binary
//! (`native/build.sh` makes the archive; `build.rs` links it).
//!
//! A [`Model`] is the loaded acoustic model, graph and language model
//! (about 250 MB for a small model); a [`Recognizer`] is one utterance's
//! decoder state on it. Kaldi's logs are silenced.

use std::ffi::{c_char, c_float, c_int, c_short, CStr, CString};
use std::path::Path;
use std::sync::Once;

use crate::engine::Word;

#[repr(C)]
struct VoskModel {
    _p: [u8; 0],
}
#[repr(C)]
struct VoskRecognizer {
    _p: [u8; 0],
}

extern "C" {
    fn vosk_set_log_level(level: c_int);
    fn vosk_model_new(path: *const c_char) -> *mut VoskModel;
    fn vosk_model_free(model: *mut VoskModel);
    fn vosk_recognizer_new(model: *mut VoskModel, rate: c_float) -> *mut VoskRecognizer;
    fn vosk_model_find_word(model: *mut VoskModel, word: *const c_char) -> c_int;
    fn vosk_recognizer_new_grm(model: *mut VoskModel, rate: c_float, grammar: *const c_char) -> *mut VoskRecognizer;
    fn vosk_recognizer_set_words(r: *mut VoskRecognizer, words: c_int);
    fn vosk_recognizer_accept_waveform_s(r: *mut VoskRecognizer, data: *const c_short, len: c_int) -> c_int;
    fn vosk_recognizer_result(r: *mut VoskRecognizer) -> *const c_char;
    fn vosk_recognizer_partial_result(r: *mut VoskRecognizer) -> *const c_char;
    fn vosk_recognizer_final_result(r: *mut VoskRecognizer) -> *const c_char;
    fn vosk_recognizer_free(r: *mut VoskRecognizer);
}

fn quiet() {
    static Q: Once = Once::new();
    // SAFETY: sets a global integer in Kaldi.
    Q.call_once(|| unsafe { vosk_set_log_level(-1) });
}

pub struct Model {
    ptr: *mut VoskModel,
}

// SAFETY: a Vosk model is read-only once loaded and may be shared between
// threads (its recognizers are not).
unsafe impl Send for Model {}
unsafe impl Sync for Model {}

impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: our pointer; recognizers hold a reference count of their own.
        unsafe { vosk_model_free(self.ptr) };
    }
}

impl Model {
    /// Loads the model folder at `dir` (seconds on a slow machine).
    pub fn load(dir: &Path) -> Result<Model, String> {
        quiet();
        let c = CString::new(dir.as_os_str().as_encoded_bytes()).map_err(|_| "bad path")?;
        // SAFETY: a valid C string; NULL on failure.
        let ptr = unsafe { vosk_model_new(c.as_ptr()) };
        if ptr.is_null() {
            return Err(format!("{}: not a Vosk model", dir.display()));
        }
        Ok(Model { ptr })
    }

    /// Whether it can hear this word at all.
    pub fn knows(&self, word: &str) -> bool {
        // SAFETY: a live model and a valid C string; -1 for a word it does not have.
        CString::new(word).is_ok_and(|w| unsafe { vosk_model_find_word(self.ptr, w.as_ptr()) } >= 0)
    }
}

pub struct Recognizer {
    ptr: *mut VoskRecognizer,
}

// SAFETY: a recognizer is used by one thread at a time (it moves, it is not shared).
unsafe impl Send for Recognizer {}

impl Drop for Recognizer {
    fn drop(&mut self) {
        // SAFETY: our pointer.
        unsafe { vosk_recognizer_free(self.ptr) };
    }
}

fn text_of(p: *const c_char, key: &str) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: Vosk returns a NUL-terminated JSON string it owns until the next call.
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy();
    serde_json::from_str::<serde_json::Value>(&s).ok().and_then(|v| v.get(key).and_then(|t| t.as_str()).map(|t| t.trim().to_string())).unwrap_or_default()
}

/// The words of a result with their times, seconds from the first sample fed.
fn words_of(p: *const c_char) -> Vec<Word> {
    if p.is_null() {
        return Vec::new();
    }
    // SAFETY: Vosk returns a NUL-terminated JSON string it owns until the next call.
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy();
    let v: serde_json::Value = serde_json::from_str(&s).unwrap_or_default();
    let list = v["result"].as_array().into_iter().flatten();
    list.filter_map(|w| Some((w["word"].as_str()?.to_string(), w["start"].as_f64()?, w["end"].as_f64()?))).collect()
}

impl Recognizer {
    pub fn new(model: &Model, rate: u32) -> Result<Recognizer, String> {
        // SAFETY: a live model; the recognizer keeps its own reference.
        let ptr = unsafe { vosk_recognizer_new(model.ptr, rate as c_float) };
        if ptr.is_null() {
            return Err("Vosk recognizer".into());
        }
        Ok(Recognizer { ptr })
    }

    /// One that hears nothing but these phrases, all as likely as each other, or something
    /// else (`[unk]`): the sound alone decides.
    pub fn among(model: &Model, rate: u32, phrases: &[String]) -> Result<Recognizer, String> {
        let all: Vec<&str> = phrases.iter().map(String::as_str).chain(["[unk]"]).collect();
        let g = CString::new(serde_json::json!(all).to_string()).map_err(|_| "bad phrase")?;
        // SAFETY: a live model and a valid C string, both read during the call.
        let ptr = unsafe { vosk_recognizer_new_grm(model.ptr, rate as c_float, g.as_ptr()) };
        if ptr.is_null() {
            return Err("Vosk recognizer".into());
        }
        Ok(Recognizer { ptr })
    }

    /// Results carry each word's time from now on ([`Recognizer::timed`]).
    pub fn time_words(&mut self) {
        // SAFETY: our recognizer.
        unsafe { vosk_recognizer_set_words(self.ptr, 1) }
    }

    /// The words of the segment that ended with their times; with `last`,
    /// everything heard since the last result.
    pub fn timed(&mut self, last: bool) -> Vec<Word> {
        // SAFETY: our recognizer; the string is read before the next call.
        words_of(unsafe { if last { vosk_recognizer_final_result(self.ptr) } else { vosk_recognizer_result(self.ptr) } })
    }

    /// Feeds mono 16-bit samples. True when Vosk found a pause (a result is ready).
    pub fn accept(&mut self, samples: &[i16]) -> bool {
        // SAFETY: a valid slice for the duration of the call.
        unsafe { vosk_recognizer_accept_waveform_s(self.ptr, samples.as_ptr(), samples.len() as c_int) == 1 }
    }

    /// The words of the segment that ended (after [`Recognizer::accept`] said so).
    pub fn result(&mut self) -> String {
        // SAFETY: our recognizer.
        text_of(unsafe { vosk_recognizer_result(self.ptr) }, "text")
    }

    /// The words so far (they may still change).
    pub fn partial(&mut self) -> String {
        // SAFETY: our recognizer.
        text_of(unsafe { vosk_recognizer_partial_result(self.ptr) }, "partial")
    }

    /// Everything heard since the last result; the recognizer starts over.
    pub fn finish(&mut self) -> String {
        // SAFETY: our recognizer.
        text_of(unsafe { vosk_recognizer_final_result(self.ptr) }, "text")
    }
}
