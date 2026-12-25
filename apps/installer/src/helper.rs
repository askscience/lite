//! lite-installer-helper: the root half of lite-installer, started with pkexec.
//! One JSON request a line on standard input, one answer a line on standard
//! output (`lite_installer_core::rpc`). It takes plans, never commands, checks
//! every plan against a fresh probe and writes nothing outside the live session.
//!
//! `--dry-run` walks an install's stages without writing.

use std::io::{stdin, stdout};

use lite_installer_core::rpc::Service;

fn main() {
    let dry_run = std::env::args().skip(1).any(|a| a == "--dry-run");
    let live = std::path::Path::new("/run/live/medium").exists();
    Service::new(dry_run, live).serve(stdin().lock(), stdout().lock());
}
