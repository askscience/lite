//! The shell's theme keys and built-in themes, on top of lite-ui's theme engine
//! ([`lite_ui::theme`]), and the shared drawing of the shell: the panel card and
//! app icons.
//!
//! Every Lite app calls [`init`] before it draws, so all of them know the same keys.
//! The keys are listed in `docs/theming.md`.

use lite_ui::theme::{self, Entry};
use lite_ui::tiny_skia::Color;
use lite_ui::{widgets, Canvas, Text};

use crate::apps::App;

/// Height of the top bar. Overlay panels start below it.
pub const BAR_H: u32 = 30;

/// The keys of the shell apps.
pub const SHELL: &[Entry] = &[
    // Top bar.
    Entry::color("bar.background", "#0c0e14/82%"),
    Entry::color("bar.border", "@veil/6%"),
    Entry::color("bar.text", "@text"),
    Entry::color("bar.date", "@muted"),
    Entry::color("bar.icon", "@text"),
    Entry::color("bar.icon_off", "@text/28%"),
    Entry::color("bar.battery_low", "#f0645a"),
    Entry::number("bar.hover", "0.10", 0.0, 0.4, 0.02),
    Entry::number("bar.open", "0.16", 0.0, 0.4, 0.02),
    // Dock.
    Entry::color("dock.background", "@background/92%"),
    Entry::color("dock.edge", "@veil/10%"),
    Entry::number("dock.radius", "20", 0.0, 30.0, 1.0),
    Entry::color("dock.separator", "@veil/14%"),
    Entry::color("dock.dot", "@text/70%"),
    Entry::color("dock.dot_focused", "@accent"),
    Entry::number("dock.hover", "0.08", 0.0, 0.4, 0.02),
    Entry::number("dock.lift", "3", 0.0, 10.0, 1.0),
    Entry::number("dock.hide_delay", "0.7", 0.0, 3.0, 0.1),
    // Launcher.
    Entry::color("launcher.backdrop", "#090b11/86%"),
    Entry::color("launcher.search", "@veil/9%"),
    Entry::color("launcher.search_icon", "#c8cdd8/90%"),
    Entry::color("launcher.placeholder", "@faint"),
    Entry::color("launcher.label", "@text"),
    Entry::number("launcher.selected", "0.14", 0.0, 0.4, 0.02),
    // Panels: quick panel, power menu, settings, theme editor.
    Entry::color("panel.card", "@panel"),
    Entry::color("panel.backdrop", "@shade/18%"),
    Entry::color("panel.settings_backdrop", "@shade/35%"),
    // Behind a top-bar status menu: clear, a click there only closes it.
    Entry::color("panel.menu_backdrop", "@shade/0%"),
    Entry::color("panel.tile", "@veil/5%"),
    Entry::color("panel.separator", "@veil/8%"),
    Entry::color("panel.icon_on", "@accent/18%"),
    Entry::color("panel.icon_off", "@veil/6%"),
    Entry::color("panel.title", "@text"),
    Entry::color("panel.label", "@text"),
    Entry::color("panel.section", "@muted"),
    Entry::number("panel.hover", "0.08", 0.0, 0.4, 0.02),
    Entry::color("panel.button", "@veil/7%"),
    Entry::color("panel.ring_hover", "@veil/40%"),
    Entry::color("panel.pinned", "@accent/22%"),
    Entry::color("panel.check", "#ffffff"),
    Entry::color("power.poweroff", "#ff8076"),
    // Workspace overview: the shade over the blurred wallpaper and over a sharp one,
    // the place of a new workspace, a window that has no picture.
    Entry::color("overview.backdrop", "@background/55%"),
    Entry::color("overview.faded", "@background/68%"),
    Entry::color("overview.desk", "@veil/10%"),
    Entry::color("overview.tile", "@panel"),
    // Lock screen: always over the darkened wallpaper, in every theme.
    Entry::color("lock.shade", "#080a10/42%"),
    Entry::color("lock.text", "#ffffff"),
    Entry::color("lock.dim", "#ffffff/72%"),
    Entry::color("lock.card", "#0c0e14/40%"),
    Entry::color("lock.error", "#ff9a90"),
    // Chat.
    Entry::color("chat.background", "@background"),
    Entry::color("chat.header_line", "@veil/6%"),
    Entry::color("chat.text", "@text"),
    Entry::color("chat.user_bubble", "#304e8c"),
    Entry::color("chat.user_text", "@text"),
    Entry::color("chat.assistant_bubble", "@veil/4.5%"),
    Entry::color("chat.error_bubble", "#aa3c3c/30%"),
    Entry::color("chat.error_text", "#ffc8c4"),
    Entry::color("chat.code_text", "#bedcff"),
    Entry::color("chat.code_background", "@shade/32%"),
    Entry::color("chat.inline_code", "@veil/9%"),
    Entry::color("chat.quote_bar", "@accent/45%"),
    Entry::color("chat.rule", "@veil/18%"),
    Entry::color("chat.table_header", "@veil/6%"),
    Entry::color("chat.table_line", "@veil/16%"),
    Entry::color("chat.link", "@accent"),
    Entry::color("chat.link_underline", "@accent/55%"),
    Entry::color("chat.button_hover", "@veil/10%"),
    Entry::color("chat.copy_button", "#282c38"),
    Entry::color("chat.send_off", "@veil/12%"),
    Entry::color("chat.chip", "@veil/7%"),
    Entry::color("chat.chip_hover", "@veil/16%"),
    Entry::color("chat.toast", "#343a4a"),
    Entry::color("chat.toast_text", "@text"),
    // Desktop widgets.
    Entry::color("widget.background", "@panel/90%"),
    Entry::color("widget.title", "@muted"),
    Entry::number("widget.radius", "18", 0.0, 30.0, 1.0),
    Entry::color("widget.edit_grid", "@veil/18%"),
    Entry::color("widget.edit_drop", "@accent/30%"),
    Entry::color("widget.edit_refused", "@danger/30%"),
];

/// The built-in themes; the first is the default.
const BUILTIN: &[(&str, &str)] = &[
    ("night", include_str!("../themes/night.json")),
    ("light", include_str!("../themes/light.json")),
    ("plain", include_str!("../themes/plain.json")),
];

/// Registers the shell keys and the built-in themes. Call it first in `main`.
pub fn init() {
    theme::register(SHELL);
    for (id, json) in BUILTIN {
        theme::add_builtin(id, json);
    }
    // Glass areas copy a blurred wallpaper where the compositor does not blur.
    lite_ui::glass::set_wallpaper(|pm, which| crate::wallpaper::paint(pm, which, false), || crate::Settings::load().wallpaper);
}

/// A color of the current theme.
pub fn c(key: &str) -> Color {
    theme::current().color(key)
}

/// A number of the current theme.
pub fn n(key: &str) -> f32 {
    theme::current().num(key)
}

pub fn fg() -> Color {
    c("palette.text")
}

pub fn dim() -> Color {
    c("palette.muted")
}

pub fn accent() -> Color {
    c("palette.accent")
}

/// A panel card, with the theme's radius, shadow and edge.
pub fn card(cv: &mut Canvas, r: lite_ui::R) {
    let t = theme::current();
    lite_ui::glass::card(cv, lite_ui::glass::Kind::Panel, r, t.num("style.radius").round(), t.color("panel.card"));
}

/// Draws an app icon at (x, y) with side `s`, or a colored tile with its initial.
pub fn app_icon(cv: &mut Canvas, text: &mut Text, app: Option<&App>, name: &str, x: f32, y: f32, s: f32) {
    if !cv.visible(x, y, s, s) {
        return;
    }
    // Made at the device size, so it stays sharp on HiDPI.
    let icon = app.and_then(|a| a.icon_at((s.round() * cv.scale()).round() as u32));
    widgets::icon_tile(cv, text, icon.as_deref(), name, x, y, s.round(), 1.0);
}
