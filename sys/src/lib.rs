//! lite-sys: the machine behind the Lite top bar and its menus.
//!
//! Everything is found at run time, so one static binary works on every
//! distribution: no per-distribution code, no library loaded with `dlopen`.
//!
//! - [`dbus`]: a small blocking D-Bus client (system and session bus).
//! - [`wifi`]: Wi-Fi through NetworkManager, else iwd, else wpa_supplicant.
//! - [`bt`]: Bluetooth through BlueZ.
//! - [`mixer`]: volume and devices through a sound server (`pactl`) or ALSA's
//!   kernel control interface.
//! - [`link`]: interfaces, signal, default route and link events (netlink).
//! - [`media`], [`mpris`]: what others play, and what this app plays, on the session bus.
//! - [`power`]: the battery: charge, charger, time left.
//! - [`rfkill`]: radio switches.
//! - [`weather`]: Open-Meteo readings, cached; the download behind feature `fetch`.
//! - [`helper`]: the session's root helper (`lite-powerctl`).

pub mod bt;
pub mod dbus;
pub mod helper;
pub mod link;
pub mod media;
pub mod mixer;
pub mod mpris;
pub mod packages;
pub mod power;
pub mod profiles;
pub mod rfkill;
pub mod weather;
pub mod wifi;
