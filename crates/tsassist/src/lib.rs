//! tsassist: a Tailscale setup assistant that works the same on every Linux
//! distribution.
//!
//! It never installs packages and never needs an init system:
//!
//! * **System mode.** When the machine already runs Tailscale (a daemon
//!   answers on `/var/run/tailscale/tailscaled.sock`), the assistant drives it
//!   through the `tailscale` CLI. Changing a root daemon's settings needs the
//!   user to be its operator; when they are not, the assistant says so and can
//!   run the one-off `tailscale set --operator=<user>` through pkexec, doas or
//!   sudo, whichever the machine has.
//! * **User mode.** Otherwise it downloads Tailscale's official static
//!   tarball (pinned version, pinned SHA-256) into the app's data directory
//!   and runs `tailscaled --tun=userspace-networking` as the user, supervised
//!   by the app. No root at any point; Serve and Funnel work the same.
//!
//! The setup is a list of [`Step`]s, each with one [`Action`]. A UI polls
//! [`Assistant::status`] while it is on screen and calls [`Assistant::act`]
//! on a click; long actions (download, sign-in, waiting for Funnel to be
//! allowed) run on a worker thread and show up in [`Status::task`]. The API
//! is plain blocking Rust with no async runtime in it, so a web server and a
//! native toolkit drive it the same way.
//!
//! ```no_run
//! use tsassist::{Action, Assistant, Config, Step};
//! let assistant = Assistant::new(Config::new("/home/me/.app/tailscale", 8080));
//! assistant.resume(); // at app start: restart the private daemon if enabled
//! let status = assistant.status();
//! if status.step == Step::SignIn {
//!     assistant.act(Action::SignIn).unwrap();
//!     // poll status() until status.login_url is set, show it, keep polling
//! }
//! ```

mod assistant;
pub mod cli;
pub mod daemon;
pub mod install;
mod layout;
pub mod localapi;
pub mod privilege;
#[cfg(feature = "qr")]
mod qr;
mod types;

pub use assistant::{active_endpoint, public_url, valid_name, Assistant, Config, Endpoint, SYSTEM_SOCKETS};
pub use cli::Cli;
pub use layout::{Layout, Settings};
#[cfg(feature = "qr")]
pub use qr::{qr_matrix, QrMatrix};
pub use types::{Action, Mode, Problem, ProblemCode, ServeRoute, Status, Step, Task};
