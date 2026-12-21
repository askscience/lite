//! Icons as functions: the catalog names controls use most, each one an
//! [`IconFn`] that draws its glyph from the icon library ([`crate::icon`]), so
//! it follows the icon set, the theme's own icons and the tint.
//!
//! Every icon fits a square of side `s` centered on (cx, cy). A name with no
//! function here is drawn with `icon::draw(cv, "ui/name", cx, cy, s, color)`.
//! Two glyphs the catalog has no equivalent for stay drawn with paths:
//! [`logout`] and [`detach`].

use resvg::tiny_skia::{Color, LineCap, LineJoin, PathBuilder, Stroke, Transform};

use crate::canvas::{fill_rrect, paint, Canvas};
use crate::icon;

/// An icon drawer: (canvas, center x, center y, side, color). Controls that show
/// an icon (buttons, chips, tabs, toolbars) take one, so an app passes its own
/// icons the same way.
pub type IconFn = fn(&mut Canvas, f32, f32, f32, Color);

macro_rules! catalog {
    ($($(#[$m:meta])* $f:ident => $name:literal,)*) => {
        $(
            $(#[$m])*
            #[doc = concat!("`", $name, "`")]
            pub fn $f(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
                icon::draw(cv, $name, cx, cy, s, color);
            }
        )*
        /// Every function of this module with its catalog name, for tests and docs.
        pub const NAMES: &[(&str, &str)] = &[$((stringify!($f), $name),)*];

        /// The catalog name an [`IconFn`] of this module draws (`None` for any
        /// other drawing): the window menu sends names, not functions.
        pub fn name_of(f: IconFn) -> Option<&'static str> {
            let fns: &[(IconFn, &'static str)] = &[$(($f as IconFn, $name),)*];
            fns.iter().find(|(g, _)| *g as usize == f as usize).map(|(_, n)| *n)
        }
    };
}

catalog! {
    // Window and navigation.
    close => "ui/close",
    /// Back in a pane stack, like `panes.js`.
    back => "ui/chevron-left",
    chevron_left => "ui/chevron-left",
    chevron_right => "ui/chevron-right",
    chevron_up => "ui/chevron-up",
    chevron_down => "ui/chevron-down",
    arrow_left => "ui/arrow-left",
    arrow_up => "ui/arrow-up",
    forward => "ui/forward",
    more => "ui/more",
    expand => "ui/expand",
    search => "ui/search",
    home => "ui/home",
    // Actions.
    plus => "ui/plus",
    minus => "ui/minus",
    check => "ui/check",
    pencil => "ui/pencil",
    trash => "ui/trash",
    copy => "ui/copy",
    download => "ui/download",
    upload => "ui/upload",
    refresh => "ui/refresh",
    undo => "ui/undo",
    redo => "ui/redo",
    send => "ui/send",
    play => "ui/play",
    pause => "ui/pause",
    stop => "ui/stop",
    pin => "ui/pin",
    link => "ui/link",
    select_all => "ui/select-all",
    archive => "ui/archive",
    eye => "ui/eye",
    // Things.
    settings => "ui/settings",
    palette => "ui/palette",
    calendar => "ui/calendar",
    history => "ui/history",
    loop_arrows => "ui/loop",
    list => "ui/list",
    list_ordered => "ui/list-ordered",
    grid => "ui/grid",
    layers => "ui/layers",
    star => "ui/star",
    user => "ui/user",
    users => "ui/users",
    mail => "ui/mail",
    doc => "ui/doc",
    file => "ui/file",
    folder => "ui/folder",
    folder_plus => "ui/folder-plus",
    image => "ui/image",
    music => "ui/music",
    filter => "ui/filter",
    network => "ui/network",
    monitor => "ui/monitor",
    warning => "ui/warning",
    info => "ui/info",
    message => "ui/message-circle",
    bell => "ui/bell",
    puzzle => "ui/puzzle",
    launcher => "ui/launcher",
    // The session.
    power => "ui/power",
    lock => "ui/lock",
    suspend => "ui/suspend",
    moon => "ui/moon",
    sun => "ui/sun",
    brightness => "ui/brightness",
    clock => "hud/clock",
}

fn stroke(pm: &mut Canvas, pb: PathBuilder, width: f32, color: Color) {
    if let Some(path) = pb.finish() {
        let st = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
        pm.stroke_path(&path, &paint(color), &st, Transform::identity(), None);
    }
}

/// Log out: a door frame and an arrow leaving it. The catalog has no such glyph
/// (LiteAura's power menu has no log out).
pub fn logout(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let w = (s * 0.1).max(1.6);
    let mut pb = PathBuilder::new();
    pb.move_to(cx + s * 0.02, cy - s * 0.38);
    pb.line_to(cx - s * 0.36, cy - s * 0.38);
    pb.line_to(cx - s * 0.36, cy + s * 0.38);
    pb.line_to(cx + s * 0.02, cy + s * 0.38);
    pb.move_to(cx - s * 0.1, cy);
    pb.line_to(cx + s * 0.4, cy);
    pb.move_to(cx + s * 0.24, cy - s * 0.16);
    pb.line_to(cx + s * 0.4, cy);
    pb.line_to(cx + s * 0.24, cy + s * 0.16);
    stroke(pm, pb, w, color);
}

/// A window with an arrow leaving it (detach), or a panel docked left (dock): the
/// chat's place. The catalog has no glyph for either.
pub fn detach(pm: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color, docked: bool) {
    let w = s * 0.72;
    let (x, y) = (cx - w / 2.0, cy - w / 2.0);
    let lw = s * 0.08;
    let mut pb = PathBuilder::new();
    if docked {
        // Box open at the top right, with an arrow out of that corner.
        pb.move_to(x + w * 0.45, y);
        pb.line_to(x, y);
        pb.line_to(x, y + w);
        pb.line_to(x + w, y + w);
        pb.line_to(x + w, y + w * 0.55);
        pb.move_to(x + w * 0.4, y + w * 0.6);
        pb.line_to(x + w + s * 0.06, y - s * 0.06);
        pb.move_to(x + w * 0.62, y - s * 0.06);
        pb.line_to(x + w + s * 0.06, y - s * 0.06);
        pb.line_to(x + w + s * 0.06, y + w * 0.32);
        stroke(pm, pb, lw, color);
    } else {
        pb.move_to(x, y);
        pb.line_to(x + w, y);
        pb.line_to(x + w, y + w);
        pb.line_to(x, y + w);
        pb.close();
        stroke(pm, pb, lw, color);
        fill_rrect(pm, x + lw, y + lw, w * 0.34, w - 2.0 * lw, 1.0, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_is_in_the_catalog() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../icons/base");
        let Ok(index) = std::fs::read_to_string(root.join("index.json")) else { return };
        let index = icon::Index::parse(&index);
        for (f, name) in NAMES {
            assert!(index.has(name), "icons::{f} -> {name} is not in the base catalog");
        }
    }
}
