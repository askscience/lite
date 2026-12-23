//! The icons lite-monitor draws: glyphs of the icon library (`lite_ui::icon`),
//! by the names LiteAura's Monitor uses (`ui/*`, `hud/*`). Every icon is also an
//! `IconFn` (the functions at the end) for the controls that take one.

use lite_ui::tiny_skia::Color;
use lite_ui::{icon, Canvas};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    Monitor,
    Warning,
    Drive,
    Burn,
    Network,
    Cpu,
    Memory,
    /// A battery filled to 0..=4 quarters.
    Battery(u8),
    BatteryCharging,
}

impl Icon {
    /// The icon's name in the library.
    pub fn name(self) -> &'static str {
        match self {
            Icon::Monitor => "ui/monitor",
            Icon::Warning => "ui/warning",
            Icon::Drive => "ui/drive",
            Icon::Burn => "ui/burn",
            Icon::Network => "ui/network",
            Icon::Cpu => "ui/speed",
            Icon::Memory => "ui/layers",
            Icon::Battery(0) => "hud/battery-0",
            Icon::Battery(1) => "hud/battery-1",
            Icon::Battery(2) => "hud/battery-2",
            Icon::Battery(3) => "hud/battery-3",
            Icon::Battery(_) => "hud/battery-4",
            Icon::BatteryCharging => "hud/battery-charging",
        }
    }
}

/// Draws `icon` in a square of side `s` centered on (cx, cy).
pub fn draw(cv: &mut Canvas, icon: Icon, cx: f32, cy: f32, s: f32, color: Color) {
    icon::draw(cv, icon.name(), cx, cy, s, color);
}

// The icons as `IconFn`s, for tabs, toolbars and empty states.

pub use lite_ui::icons::{close, layers, list, monitor, pause, play, refresh, search, stop};
