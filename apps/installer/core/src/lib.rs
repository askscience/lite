//! The logic of lite-installer, ported from LiteAura's installer plugin and its
//! helper: the plan and its rules ([`plan`]), reading the machine ([`probe`]),
//! the disk layout ([`layout`]), what the window holds ([`wizard`]), writing to
//! disk ([`engine`]) and how the window reaches the root helper ([`rpc`]).
//!
//! Nothing here draws. Only [`engine`] writes to a disk, only through its
//! [`engine::System`], and only the root helper gives it the real one.

pub mod engine;
pub mod layout;
pub mod plan;
pub mod probe;
pub mod rpc;
pub mod sim;
pub mod wizard;
