//! The one privileged step the system mode may need: making this user the
//! system daemon's operator. Whatever tool the machine has is found at
//! runtime: pkexec (shows a graphical password prompt when a polkit agent
//! runs), otherwise doas or sudo, but only when they work without a terminal
//! (`-n`). With none of them the UI shows the command instead.

use std::path::PathBuf;

use crate::cli::find_program;

/// A way to run one command as root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Helper {
    pub program: PathBuf,
    /// Arguments before the command.
    pub args: Vec<String>,
}

impl Helper {
    /// The name shown in the UI (`pkexec`, `doas`, `sudo`).
    pub fn name(&self) -> String {
        self.program
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// The helper to use, if any. pkexec needs a graphical session; doas and sudo
/// are used only if they already run without asking for a password.
pub fn find_helper() -> Option<Helper> {
    let graphical = std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
    if graphical {
        if let Some(program) = find_program("pkexec") {
            return Some(Helper { program, args: Vec::new() });
        }
    }
    for name in ["doas", "sudo"] {
        if let Some(program) = find_program(name) {
            let ok = std::process::Command::new(&program)
                .args(["-n", "true"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                return Some(Helper { program, args: vec!["-n".into()] });
            }
        }
    }
    None
}

/// The effective user's login name.
pub fn current_user() -> Option<String> {
    // SAFETY: getpwuid_r writes into our buffer; the result points into it.
    unsafe {
        let uid = libc::geteuid();
        let mut pwd: libc::passwd = std::mem::zeroed();
        let mut buf = vec![0 as libc::c_char; 4096];
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let rc = libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result);
        if rc == 0 && !result.is_null() && !pwd.pw_name.is_null() {
            let name = std::ffi::CStr::from_ptr(pwd.pw_name).to_string_lossy().into_owned();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    std::env::var("USER").ok().filter(|u| !u.is_empty())
}

pub fn is_root() -> bool {
    // SAFETY: no arguments, no side effects.
    unsafe { libc::geteuid() == 0 }
}

/// The command a user can run once by hand to become the operator.
pub fn operator_command(user: &str) -> String {
    format!("sudo tailscale set --operator={user}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_user() {
        assert!(current_user().is_some());
        assert_eq!(operator_command("ann"), "sudo tailscale set --operator=ann");
    }
}
