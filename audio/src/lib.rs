//! lite-audio: sound for Lite's apps, in Rust from the file to the card.
//!
//! - [`decode`]: MP3, FLAC, Ogg Vorbis, AAC (ADTS, MP4/M4A), ALAC and WAV
//!   with symphonia, into 16-bit stereo.
//! - [`sink`]: where the sound goes: the ALSA kernel interface with no
//!   library (a static musl binary plays), a sound server's player through a
//!   pipe, or a null or WAV sink for tests.
//! - [`stream`] and [`http`]: HTTP and HTTPS streams (Icecast, Shoutcast,
//!   podcasts) with a bounded buffer, in-stream titles and reconnects.
//! - [`player`]: the engine: a decoding thread, gapless changes, seek,
//!   pause, volume, events on a pipe for a `poll` loop.
//! - [`resample`]: for a card that refuses the track's rate.
//! - [`tone`]: test signals as WAV files.
//! - [`capture`]: recording, mono at the asked rate (16 kHz for speech),
//!   from the kernel's capture device, a sound server's recorder or a file.
//!
//! See `audio/README.md` for the choices (why no libasound) and the numbers.

pub mod capture;
pub mod decode;
pub mod http;
pub mod player;
pub mod resample;
pub mod sink;
pub mod stream;
pub mod tone;

pub use player::{Engine, Event, Item, Media, State, Status};
pub use sink::Spec;
