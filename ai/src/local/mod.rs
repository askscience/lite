//! Local models: finding them, choosing a quantization, downloading,
//! running, deleting. Settings › Assistant › Local models draws what is here.
//!
//! - [`hub`]: Hugging Face's search and a model's quantizations, with sizes
//!   and SHA-256; the optional token;
//! - [`fit`]: whether one fits this computer, and which to recommend;
//! - [`gguf`]: what a model's file says of itself;
//! - [`library`]: the models already on this computer, wherever a program
//!   left them, and deleting one;
//! - [`engine`]: llama.cpp's server, downloaded or the user's;
//! - [`server`]: running it for the chat, one model at a time, gone when idle;
//! - [`jobs`]: the downloads, in a process of their own;
//! - [`fetch`]: one file, continued where it stopped, checked, from known hosts.
//!
//! Nothing is downloaded, started or chosen before the user asks.

use serde::{Deserialize, Serialize};

pub mod engine;
#[cfg(feature = "net")]
pub mod fetch;
pub mod fit;
pub mod gguf;
pub mod hub;
pub mod jobs;
pub mod library;
pub mod server;

/// Why a download ended without its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    /// No connection, or it kept breaking.
    Network,
    /// An address that is not one of the known hosts.
    Host,
    /// The model wants an account that accepted its terms.
    Denied,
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
