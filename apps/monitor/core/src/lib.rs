//! The core of monitor: the plugin's logic without the LiteAura host, used by
//! the lite-monitor app. Detached from LiteAura's plugins/monitor by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod gpu;
pub mod guard;
pub mod kill;
pub mod procs;
pub mod sampler;
pub mod sys;
