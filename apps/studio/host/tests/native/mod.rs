//! The host and the plug-ins of the tests, built for this machine's own C
//! library: the tests themselves may be static programs, which open no plug-in.

use std::path::PathBuf;
use std::sync::OnceLock;

/// The folder with `lite-studio-host` and `examples/`.
pub fn built() -> PathBuf {
    static MADE: OnceLock<PathBuf> = OnceLock::new();
    MADE.get_or_init(|| {
        let mut c = std::process::Command::new(env!("CARGO"));
        c.args(["build", "-q", "-p", "lite-studio-host", "--bins", "--examples", "--features", "test-plugins"]);
        c.env_remove("CARGO_BUILD_TARGET").env_remove("RUSTFLAGS");
        if !cfg!(debug_assertions) {
            c.arg("--release");
        }
        assert!(c.status().unwrap().success());
        // Programs land in target/, whatever folder the build itself uses.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).ancestors().find(|d| d.join("Cargo.lock").exists()).unwrap().to_path_buf();
        root.join("target").join(if cfg!(debug_assertions) { "debug" } else { "release" })
    })
    .clone()
}
