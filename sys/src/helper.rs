//! The session's root helper, for the few actions a user may not do alone.
//!
//! `lite-powerctl` (package lite-session, `/usr/local/sbin` or `/usr/sbin`) runs
//! through `doas -n`, else `sudo -n`; the doas rule installed with the session
//! allows exactly that script without a password. Every command it accepts is
//! listed in `session/README.md`.

use std::process::{Command, Stdio};

/// The helper's path: a hand install or a distribution package.
pub fn path() -> &'static str {
    ["/usr/local/sbin/lite-powerctl", "/usr/sbin/lite-powerctl"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
        .unwrap_or("/usr/local/sbin/lite-powerctl")
}

/// Runs `lite-powerctl <args>` as root without asking for a password.
pub fn run(args: &[&str]) -> Result<(), String> {
    let helper = path();
    if !std::path::Path::new(helper).exists() {
        return Err(format!("{helper} is not installed"));
    }
    for elevate in ["doas", "sudo"] {
        let ok = Command::new(elevate)
            .arg("-n")
            .arg(helper)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            return Ok(());
        }
    }
    Err(format!("{helper} {}: not allowed (doas rule missing?)", args.join(" ")))
}
