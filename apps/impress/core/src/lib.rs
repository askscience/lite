//! The core of impress: the plugin's logic without the LiteAura host, used by
//! the lite-impress app. Detached from LiteAura's plugins/impress by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod foreign;
pub mod geometry;
pub mod model;
pub mod odpx;
pub mod package;
pub mod pptx;
