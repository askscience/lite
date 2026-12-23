//! When the graphics card cannot be used: [`lite_games::notice`] in place of the
//! game, never only a line on stderr.
//!
//! Bevy panics when it finds no card, and there is no other way to hear of it:
//! until the first frame a panic of the renderer turns this process into
//! `lite-happywalk --graphics-help`, which shows the window. A card that is
//! really the processor is found at the first frame and ends the same way,
//! unless the player already chose to play on it.

use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use lite_games::{graphics, notice, SOFTWARE_OK};

use crate::APP;

pub const FLAG: &str = "--graphics-help";
const SOFTWARE: &str = "software";

static DRAWS: AtomicBool = AtomicBool::new(false);

/// This program again, as it was started, with other arguments. The socket goes
/// first: the new one is not a second start.
fn become_this(args: &[&str], software: bool) -> ! {
    crate::bus::stop();
    let mut c = Command::new(std::env::current_exe().unwrap_or_else(|_| APP.into()));
    c.args(args);
    if software {
        c.env(SOFTWARE_OK, "1");
    }
    let e = c.exec();
    eprintln!("{APP}: {e}");
    std::process::exit(1);
}

/// Whether a panic is the renderer's: where it was, in the engine's sources.
fn of_the_renderer(file: &str) -> bool {
    ["bevy_render", "wgpu"].iter().any(|c| file.contains(c))
}

/// From now to the first frame, a panic of the renderer shows the window.
pub fn watch() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        usual(info);
        if !DRAWS.load(Ordering::Relaxed) && info.location().is_some_and(|l| of_the_renderer(l.file())) {
            become_this(&[FLAG], false);
        }
    }));
}

/// The first frame: there is a card. Is it one?
pub fn first_frame(info: Option<Res<RenderAdapterInfo>>) {
    DRAWS.store(true, Ordering::Relaxed);
    if info.is_some_and(|i| lite_games::is_software(&i.name)) && std::env::var_os(SOFTWARE_OK).is_none() {
        become_this(&[FLAG, SOFTWARE], false);
    }
}

/// `--graphics-help [software]`: the window, then the game again or nothing.
pub fn run(kind: Option<&str>) -> i32 {
    let software = kind == Some(SOFTWARE);
    match notice::show(notice::Game { name: "Happy Walk", app: APP }, graphics::look(software)) {
        notice::Choice::Again => become_this(&[], software),
        notice::Choice::Close => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_renderer_asks_for_help() {
        assert!(of_the_renderer("/r/bevy_render-0.20.1/src/renderer/mod.rs"));
        assert!(of_the_renderer("/r/wgpu-29.0.0/src/backend/wgpu_core.rs"));
        assert!(!of_the_renderer("game/src/city.rs"));
        assert!(!of_the_renderer("/r/bevy_ecs-0.20.1/src/world/mod.rs"));
    }
}
