//! lite-voice: Lite's speech to text and text to speech.
//!
//! - [`plan`]: which engine listens and which speaks, by the machine's tier
//!   ([`lite_hw::Tier`]), the settings and what is installed;
//! - [`engine`]: the [`Voice`]: listen once (microphone, endpointing,
//!   engine), transcribe a file, speak (synthesis a sentence ahead of
//!   playback through lite-audio);
//! - [`vosk`] and [`espeak`]: the offline engines, linked statically
//!   (`offline` feature), behind [`offline`]'s stand-ins otherwise;
//! - [`piper`]: Piper's neural voices, run by the `lite-voice-piper` helper
//!   (ONNX Runtime) with phonemes from eSpeak NG; [`piper_voices`] pins them;
//! - [`qwen`]: Qwen3-TTS through `tts-server`, when asked for;
//! - [`whisper`]: Faster Whisper through its helper, once a model is downloaded;
//! - [`remote`]: OpenAI-compatible `/audio/transcriptions` and
//!   `/audio/speech` on a saved setup of Settings › Assistant;
//! - [`models`]: Vosk models downloaded on demand, pinned by SHA-256;
//! - [`lang`]: Lite's 26 languages, their models and voices;
//! - [`vad`]: energy voice activity detection and endpointing;
//! - [`wake`]: the wake words, "hey" and the assistant's name; [`wave`]: the shape of a sound;
//! - [`text`]: Markdown made speakable, cut into sentences;
//! - [`config`]: the settings, in `~/.config/lite/voice.json`;
//! - [`client`]: the daemon's messages, for the dock and the chat;
//! - [`status`]: what Settings › Voice shows.
//!
//! Without the `engine` feature only [`client`], [`config`], [`lang`],
//! [`paths`] and [`status`]'s types are built: what an app that talks to the
//! daemon needs.
//!
//! See `voice/README.md` and `docs/voice.md`.

pub mod client;
pub mod config;
#[cfg(feature = "engine")]
pub mod engine;
#[cfg(feature = "offline")]
pub mod espeak;
pub mod lang;
#[cfg(feature = "engine")]
pub mod models;
#[cfg(feature = "engine")]
pub mod offline;
pub mod paths;
#[cfg(feature = "engine")]
pub mod piper;
#[cfg(feature = "engine")]
pub mod piper_voices;
#[cfg(feature = "engine")]
pub mod plan;
#[cfg(feature = "engine")]
pub mod qwen;
#[cfg(feature = "engine")]
pub mod remote;
pub mod status;
#[cfg(feature = "engine")]
pub mod text;
#[cfg(feature = "engine")]
pub mod vad;
#[cfg(feature = "offline")]
pub mod vosk;
pub mod wake;
pub mod wave;
#[cfg(feature = "engine")]
pub mod whisper;

pub use config::Config;
#[cfg(feature = "engine")]
pub use engine::{Error, Event, Voice};
