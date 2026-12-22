//! Is this the user's login password? The password vault is created only
//! under it, as in LiteAura (where core checked it).
//!
//! Lite has no server to ask, so it asks PAM's own helper, `unix_chkpwd`
//! (setgid shadow on Debian and Fedora, part of linux-pam on Alpine), which
//! checks the calling user's password read from its standard input. Without
//! the helper (a system without PAM) the password cannot be checked, and the
//! vault takes the password the user chose: it still seals everything under
//! it.

use std::io::Write;
use std::process::{Command, Stdio};

use lite_compat::errors::AppError;

const HELPERS: &[&str] = &["/usr/sbin/unix_chkpwd", "/sbin/unix_chkpwd", "/usr/bin/unix_chkpwd"];

pub fn confirm(password: &str) -> Result<bool, AppError> {
    let Some(helper) = HELPERS.iter().find(|p| std::path::Path::new(p).exists()) else {
        return Ok(true);
    };
    let user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).unwrap_or_default();
    if user.is_empty() {
        return Ok(true);
    }
    let mut child = Command::new(helper)
        .arg(&user)
        .arg("nonull")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AppError::Internal(format!("unix_chkpwd: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        // The helper reads the password up to a NUL.
        let _ = stdin.write_all(password.as_bytes());
        let _ = stdin.write_all(&[0]);
    }
    let status = child.wait().map_err(|e| AppError::Internal(format!("unix_chkpwd: {e}")))?;
    Ok(status.success())
}
