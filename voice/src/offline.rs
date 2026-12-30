//! The offline engines when this binary has them (`offline` feature: Vosk
//! and eSpeak NG linked statically), and stand-ins with the same calls that
//! say so when it does not (a development build without the native archive).

/// Vosk and eSpeak NG are built in.
pub const BUILT: bool = cfg!(feature = "offline");

#[cfg(feature = "offline")]
pub use crate::espeak::Espeak;
#[cfg(feature = "offline")]
pub use crate::vosk::{Model, Recognizer};

#[cfg(not(feature = "offline"))]
mod stand_in {
    use std::path::Path;

    const NOT_BUILT: &str = "this lite-voice was built without its offline engines (the `offline` feature)";

    pub struct Model;

    impl Model {
        pub fn load(_dir: &Path) -> Result<Model, String> {
            Err(NOT_BUILT.into())
        }
        pub fn knows(&self, _word: &str) -> bool {
            false
        }
    }

    pub struct Recognizer;

    impl Recognizer {
        pub fn new(_model: &Model, _rate: u32) -> Result<Recognizer, String> {
            Err(NOT_BUILT.into())
        }
        pub fn among(_model: &Model, _rate: u32, _phrases: &[String]) -> Result<Recognizer, String> {
            Err(NOT_BUILT.into())
        }
        pub fn time_words(&mut self) {}
        pub fn timed(&mut self, _last: bool) -> Vec<crate::engine::Word> {
            Vec::new()
        }
        pub fn accept(&mut self, _samples: &[i16]) -> bool {
            false
        }
        pub fn result(&mut self) -> String {
            String::new()
        }
        pub fn partial(&mut self) -> String {
            String::new()
        }
        pub fn finish(&mut self) -> String {
            String::new()
        }
    }

    pub struct Espeak;

    impl Espeak {
        pub fn available() -> bool {
            false
        }
        pub fn rate() -> u32 {
            22_050
        }
        pub fn stop() {}
        pub fn synth(_text: &str, _voice: &str, _speed: f32, _pitch: u8) -> Result<(Vec<i16>, u32), String> {
            Err(NOT_BUILT.into())
        }
        pub fn ipa(_text: &str, _voice: &str) -> Result<Vec<crate::piper::Clause>, String> {
            Err(NOT_BUILT.into())
        }
    }
}

#[cfg(not(feature = "offline"))]
pub use stand_in::{Espeak, Model, Recognizer};
