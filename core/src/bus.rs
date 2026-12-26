//! How the apps of the shell talk: short text messages on datagram sockets.
//!
//! Every app listens on `$XDG_RUNTIME_DIR/lite/<name>.sock` (see
//! [`lite_ui::app::send`]). The messages are listed in `docs/messages.md`; this module
//! holds the app names and the few exchanges several apps make.

use std::process::Command;

pub const BACKGROUND: &str = "lite-background";
pub const BAR: &str = "lite-bar";
pub const DOCK: &str = "lite-dock";
pub const LAUNCHER: &str = "lite-launcher";
pub const QUICK: &str = "lite-quick";
pub const POWER: &str = "lite-power";
pub const SETTINGS: &str = "lite-settings";
pub const CHAT: &str = "lite-chat";
pub const THEME: &str = "lite-theme";
pub const WIDGETS: &str = "lite-widgets";
pub const NOTIFICATIONS: &str = "lite-notifications";
pub const KEYBOARD: &str = "lite-keyboard";
pub const OVERVIEW: &str = "lite-overview";
/// The strip over the keys of a MacBook Pro.
pub const TOUCHBAR: &str = "lite-touchbar";
pub const CLIPBOARD: &str = "lite-clipboard";
/// The idle watch (`lite-lock --daemon`); the lock screen itself is [`LOCK_SCREEN`].
pub const LOCK: &str = "lite-lock";
pub const LOCK_SCREEN: &str = "lite-lock-screen";

/// The full-screen panels: at most one is open at a time (the notification
/// center counts as one). (Settings is an ordinary window: a panel opening
/// does not close it.)
pub const PANELS: [&str; 7] = [LAUNCHER, QUICK, POWER, THEME, NOTIFICATIONS, OVERVIEW, CLIPBOARD];

/// Sends `msg` to app `name`. False when it is not running.
pub fn send(name: &str, msg: &str) -> bool {
    lite_ui::app::send(name, msg)
}

/// Sends `msg` to app `name`, starting the app when it is not running.
///
/// A stopped app is started as `<name> <msg>`: every app understands its own
/// commands on the command line and starts in the asked state (a panel asked to
/// `open` or `toggle` starts open). No retry loop, so no second copy can race in.
pub fn send_or_start(name: &str, msg: &str) {
    if send(name, msg) {
        return;
    }
    // `sh` returns at once; the app is re-parented to init, so nobody has to reap it.
    let _ = Command::new("sh")
        .arg("-c")
        .arg(r#"setsid "$0" "$1" >/dev/null 2>&1 &"#)
        .arg(name)
        .arg(msg)
        .status();
}

/// A panel opened: the others close, the bar highlights its button.
pub fn panel_opened(me: &str) {
    for p in PANELS {
        if p != me {
            send(p, "close");
        }
    }
    send(BAR, &format!("opened {me}"));
}

/// A panel closed: the bar drops its highlight.
pub fn panel_closed(me: &str) {
    send(BAR, &format!("closed {me}"));
}

/// The settings file changed: the apps that show settings read it again.
pub fn settings_changed() {
    for app in [BAR, DOCK, BACKGROUND, SETTINGS, LOCK, CLIPBOARD, TOUCHBAR] {
        send(app, "reload");
    }
}

/// Volume, light, Wi-Fi or battery changed: who shows them reads them again.
pub fn status_changed() {
    send(BAR, "status");
    send(TOUCHBAR, "status");
}

/// Command line of a panel app (`open`, `close`, `toggle`).
///
/// With a command and the app running, the command is sent and the process exits.
/// Returns whether the app should run, and whether it starts open: a panel asked to
/// open that was not running opens as soon as it is up.
pub fn panel_command_line(name: &str) -> bool {
    match std::env::args().nth(1).as_deref() {
        None => false,
        Some(c @ ("open" | "toggle" | "close")) => {
            if send(name, c) {
                std::process::exit(0);
            }
            if c == "close" {
                std::process::exit(0);
            }
            true
        }
        Some(_) => {
            eprintln!("usage: {name} [open|close|toggle]");
            std::process::exit(2);
        }
    }
}
