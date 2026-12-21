//! The core of pdf: the plugin's logic without the LiteAura host, used by
//! the lite-pdf app. Detached from LiteAura's plugins/pdf by
//! scripts/port-plugin.py; this copy is now Lite's own.

// Kept as LiteAura wrote it: long tuples and index loops in the composer and
// the text editor.
#![allow(clippy::type_complexity, clippy::needless_range_loop)]

pub mod afm;
pub mod compose;
pub mod craft;
pub mod doc;
pub mod fonts;
pub mod ops;
pub mod stream_edit;
