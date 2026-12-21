//! lite-polkit-agent: the session's polkit authentication agent.
//!
//! When an app asks for something only an administrator may do (installing
//! software through PackageKit or apk-polkit-rs, adding a repository), polkit
//! asks the session's agent to check who is at the keyboard. Lite starts this
//! one with the session (`session/sway-config`). It registers on the system
//! bus and sleeps; each request opens a small window (`--dialog`) that asks
//! the password and hands it to polkit's own helper, never logging or keeping
//! it. See `agent.rs` (D-Bus), `dialog.rs` (the window), `helper.rs` (the PAM
//! conversation) and docs/store.md.
//!
//! ```sh
//! lite-polkit-agent            # the agent (started by the session)
//! lite-polkit-agent --dialog   # the window, started by the agent (request on stdin)
//! ```

mod agent;
mod dialog;
mod helper;
mod users;

use serde::{Deserialize, Serialize};

pub const APP: &str = "lite-polkit-agent";

/// A request as the agent hands it to the dialog (JSON on its stdin).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub action: String,
    /// polkit's message, already in the session's language.
    pub message: String,
    pub icon: String,
    pub cookie: String,
    /// The program that asks, when polkit says (pkexec).
    #[serde(default)]
    pub program: String,
    pub users: Vec<UserRec>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserRec {
    pub uid: u32,
    pub name: String,
    pub display: String,
}

impl From<users::User> for UserRec {
    fn from(u: users::User) -> UserRec {
        UserRec { uid: u.uid, name: u.name, display: u.display }
    }
}

fn main() {
    let code = match std::env::args().nth(1).as_deref() {
        Some("--dialog") => dialog::run(),
        Some("--help" | "-h") => {
            println!("usage: lite-polkit-agent [--dialog]");
            0
        }
        _ => {
            if !helper::available() {
                eprintln!("{APP}: polkit-agent-helper-1 not found; password prompts will fail (install polkit)");
            }
            agent::run()
        }
    };
    std::process::exit(code);
}
