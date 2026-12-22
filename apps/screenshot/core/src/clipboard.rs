//! Put a PNG on the session's clipboard.
//!
//! lite-ui's clipboard (`wlr-data-control` on the app's own connection) only
//! serves text and only while the app runs, and a screenshot taken with the
//! Print key comes from a process that quits right after. So the copy goes
//! through `wl-copy`, which takes the bytes on stdin, forks into the
//! background and serves the clipboard as `image/png` until something else
//! is copied.

use std::io::Write;
use std::process::{Command, Stdio};

fn which(bin: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

/// Is `wl-copy` on the PATH?
pub fn available() -> bool {
    which("wl-copy")
}

/// Copy `png` to the session's clipboard.
pub fn copy_png(png: &[u8]) -> Result<(), String> {
    if !available() {
        return Err("wl-copy is not installed (package wl-clipboard)".into());
    }
    let mut cmd = Command::new("wl-copy");
    cmd.args(["--type", "image/png"]);
    if let Some(socket) = shiny_wlcapture::socket() {
        cmd.env("WAYLAND_DISPLAY", socket);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        // Not piped: the forked selection server keeps its copy of the
        // descriptors open, so reading a pipe to its end would block here.
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run wl-copy: {e}"))?;
    child.stdin.take().ok_or("wl-copy has no stdin")?.write_all(png).map_err(|e| format!("wl-copy: {e}"))?;
    // It exits once it has forked its selection server.
    let status = child.wait().map_err(|e| format!("wl-copy: {e}"))?;
    if !status.success() {
        return Err(format!("wl-copy failed ({status})"));
    }
    Ok(())
}
