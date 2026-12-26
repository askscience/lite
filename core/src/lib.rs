//! lite-core: the parts the Lite shell apps share.
//!
//! - [`apps`]: installed apps from desktop entries, their icons, launching.
//! - [`settings`]: the shell settings file (dock, icon size, wallpaper, pinned apps).
//! - [`sway`]: a minimal sway IPC client (window list, commands, events).
//! - [`displays`]: the screens: scale, mode, place, on and off, and the file they are kept in.
//! - [`input`]: the touchpad, the mouse and the keyboard, and the file they are kept in.
//! - [`system`]: backlight, volume, Wi-Fi, power actions.
//! - [`status`]: battery and Wi-Fi level as the bar shows them.
//! - [`theme`]: colors, the panel card, app icons, the bar height.
//! - [`wallpaper`]: background presets.
//! - [`widgets`]: desktop widgets: grid, layout, manifests, the host of an app's widgets.
//! - [`bus`]: app names and the messages between apps.
//! - [`mime`], [`open`]: a file's type, and the app that opens it or a link.
//! - [`print`]: the print dialog (Scan & Print) for any app's document.
//! - [`overlay`]: the host of a full-screen panel, with its fades.

pub mod ai;
pub mod apps;
pub mod bus;
pub mod displays;
pub mod input;
pub mod mime;
pub mod open;
pub mod overlay;
pub mod paths;
pub mod print;
pub mod settings;
pub mod status;
pub mod sway;
pub mod system;
pub mod text;
pub mod theme;
pub mod tone;
pub mod wallpaper;
pub mod widgets;

pub use settings::Settings;
