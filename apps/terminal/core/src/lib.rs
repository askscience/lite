//! The core of lite-terminal: everything but the drawing. The PTY, the
//! VT/xterm emulator, the keys and mouse encodings, the shell integration,
//! the settings and palettes, the pane tree, and the assistant's command runs
//! with LiteAura's guard. Detached from LiteAura's plugins/terminal by
//! scripts/port-plugin.py (`integration`); the rest is Lite's own, since
//! LiteAura drew with xterm.js in the browser.

pub mod exec;
pub mod guard;
pub mod input;
pub mod integration;
pub mod palette;
pub mod panes;
pub mod pty;
pub mod settings;
pub mod term;
pub mod tools;
pub mod widget;
