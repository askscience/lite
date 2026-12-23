//! The downloads Settings starts: YuE2 for songs ([`crate::music::yue2`]) and
//! Qwen3-TTS for speech ([`crate::qwen_tts`]).
//!
//! - [`jobs`]: the list of them, in a process of its own;
//! - `fetch`: one file, continued where it stopped, checked, from known hosts;
//! - `unpack`: the program in an archive.

use serde::{Deserialize, Serialize};

#[cfg(feature = "net")]
pub mod fetch;
pub mod jobs;
#[cfg(feature = "net")]
mod unpack;

/// Where the models are published.
pub const HUB: &str = "https://huggingface.co";

/// Why a download ended without its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    /// No connection, or it kept breaking.
    Network,
    /// An address that is not one of the known hosts.
    Host,
    /// It is not there any more.
    Gone,
    /// Not the file that was promised: discarded.
    Checksum,
    /// The disk is full.
    Disk,
    /// The program does not run here.
    Engine,
    /// Paused or cancelled.
    Stopped,
}
