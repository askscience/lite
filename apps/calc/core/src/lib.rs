//! The core of calc: the plugin's logic without the LiteAura host, used by
//! the lite-calc app. Detached from LiteAura's plugins/calc by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod banding;
pub mod chart;
pub mod engine;
pub mod eval;
pub mod extras;
pub mod fill;
pub mod functions;
pub mod locale;
pub mod more;
pub mod numfmt;
pub mod ods_chart;
pub mod ods_io;
pub mod outside;
pub mod rich;
pub mod rules;
pub mod setup;
pub mod shared;
pub mod store;
pub mod workbook;
pub mod xlsx;
