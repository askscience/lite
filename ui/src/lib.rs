//! aura-ui: a small UI toolkit for Wayland clients drawn on the CPU.
//!
//! Made for machines without a usable GPU, where every pixel costs: nothing is drawn
//! twice and nothing is copied that did not change.
//!
//! - [`Canvas`]: a drawing target that can stand for any rectangle of a surface, so a
//!   frame repaints only what changed (calls outside it are skipped).
//! - [`Text`]: font loading, glyph cache, measuring and drawing.
//! - [`icons`], [`widgets`]: vector icons and controls (cards, switches, sliders, tiles).
//! - [`anim`]: time-based animations with easing, and hover fades.
//! - [`Surface`]: a wl_shm surface with a persistent back buffer, damage tracking per
//!   buffer, zero-copy RGBA upload when the compositor takes it, frame callbacks
//!   for animations paced by the display, and fades done by the compositor
//!   (alpha-modifier) so a fading surface is not redrawn.
//! - [`Keymap`]: keys read through the XKB keymap (layouts, accents, Ctrl shortcuts).
//!
//! A client implements its own `Dispatch` for the shell it uses (layer-shell, xdg) and
//! hands wl_buffer, wl_shm and wl_callback events to aura-ui with [`delegate_ui!`].

pub mod anim;
pub mod canvas;
pub mod color;
pub mod geom;
pub mod icons;
pub mod image;
pub mod keys;
pub mod surface;
pub mod text;
pub mod widgets;

pub use canvas::Canvas;
pub use color::{rgba, Theme};
pub use geom::{inside, overlaps, R};
pub use keys::{Key, Keymap};
pub use surface::Surface;
pub use text::{Text, Weight};

pub use resvg;
pub use resvg::tiny_skia;
pub use wayland_client;
pub use wayland_protocols;

/// Routes the wl_shm, wl_shm_pool, wl_buffer and wl_callback events of aura-ui
/// surfaces of the client state `$state` to aura-ui.
#[macro_export]
macro_rules! delegate_ui {
    ($state:ty) => {
        $crate::wayland_client::delegate_dispatch!($state: [$crate::wayland_client::protocol::wl_shm::WlShm: ()] => $crate::surface::Ui);
        $crate::wayland_client::delegate_dispatch!($state: [$crate::wayland_client::protocol::wl_shm_pool::WlShmPool: $crate::surface::PoolData] => $crate::surface::Ui);
        $crate::wayland_client::delegate_dispatch!($state: [$crate::wayland_client::protocol::wl_buffer::WlBuffer: $crate::surface::BufFlag] => $crate::surface::Ui);
        $crate::wayland_client::delegate_dispatch!($state: [$crate::wayland_client::protocol::wl_callback::WlCallback: $crate::surface::FrameFlag] => $crate::surface::Ui);
        $crate::wayland_client::delegate_dispatch!($state: [$crate::surface::AlphaManager: ()] => $crate::surface::Ui);
        $crate::wayland_client::delegate_dispatch!($state: [$crate::surface::AlphaSurface: ()] => $crate::surface::Ui);
    };
}
