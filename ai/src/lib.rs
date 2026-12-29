//! lite-ai: Lite's AI settings, the logic behind Settings › Assistant and the
//! chat's endpoint. Rust only, no UI: the Settings page draws and calls,
//! the chat reads the same setup.
//!
//! It follows LiteAura's Settings › Assistant (`web/js/settings/assistant.js`,
//! `localModel.js`) and the server code behind it (`services/ai_profiles.rs`,
//! `ai_context.rs`, `local_launch.rs`, `local_ai.rs`, `api/ai.rs`):
//!
//! - [`config`]: the setup in use (AI on or off, the assistant's name, the
//!   provider, Ollama's model, an OpenAI-compatible endpoint's URL, key and
//!   model, the thinking level, the model for summaries, the idle time) in
//!   `~/.config/lite/ai.json` (0600), with a one-time import of the chat's
//!   old `chat.conf`;
//! - [`profiles`]: saved setups (save, apply, rename by saving, delete, the
//!   window and start and stop commands of each);
//! - [`presets`]: known OpenAI-compatible services (DeepSeek, OpenRouter,
//!   Groq...) and local servers by name, offered by hardware tier;
//! - [`models`]: the provider's model list and reachability, every saved
//!   setup's models;
//! - [`context`]: context windows (fixed by hand, asked of the server, known
//!   families) and "about N pages";
//! - [`ask`]: one question, one answer, for programs that are not the chat (the
//!   games);
//! - [`music`]: who writes songs for Studio (this computer, a server of the
//!   user's own, a service, one described in a file), with its own saved
//!   profiles;
//! - [`image`]: who draws pictures for the chat (an engine on this computer, a
//!   server of the user's own, a service);
//! - [`qwen_tts`]: Qwen3-TTS, a voice for lite-voice: its models and engine;
//! - [`downloads`]: what Settings downloads, in a process of its own;
//! - [`daemon`]: the small processes behind Settings and the chat;
//! - [`launch`]: local servers started on demand and stopped when idle;
//! - [`ollama`]: the machine's Ollama or a private copy (download with a
//!   pinned SHA-256, a supervisor), model list and delete;
//! - [`neutrino`]: the other local model, Neutrino-2, on a card with 8 GB;
//! - [`strata`]: the local Qwen4 model on an RDNA1 Radeon (hardware probe,
//!   adopting an engine and model already there);
//! - [`machine`]: whether this computer can run local models at all.
//!
//! Every network call blocks: call them from a worker thread. Plain HTTP is
//! always built in; HTTPS and the Ollama download need the `net` feature.

pub mod ask;
pub mod config;
pub mod context;
pub mod curl;
pub mod daemon;
pub mod downloads;
pub mod first;
mod gguf;
pub mod http;
pub mod image;
pub mod launch;
pub mod machine;
pub mod models;
pub mod music;
pub mod ollama;
pub mod paths;
pub mod presets;
pub mod profiles;
pub mod qwen_tts;
pub mod service;
pub mod neutrino;
pub mod strata;
pub mod strata_install;
pub mod url;
pub mod vision;

#[cfg(test)]
mod testing;

pub use config::{Config, Endpoint, Profile};
pub use profiles::ProfileSummary;
