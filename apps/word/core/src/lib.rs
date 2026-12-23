//! The core of word: the plugin's logic without the LiteAura host, used by
//! the lite-word app. Detached from LiteAura's plugins/word by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod engine;
pub mod extras;
pub mod find;
pub mod templates;
