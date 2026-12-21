//! Links Vosk and eSpeak NG when the `offline` feature is on: the archive
//! `native/build.sh` makes (lib/liblitevoice.a and the C++ runtime beside
//! it), found at `LITE_VOICE_NATIVE`, else
//! `~/.cache/lite-voice-native/<version>-<arch>-musl`.

use std::path::PathBuf;

const NATIVE_VERSION: &str = "1";

fn main() {
    println!("cargo:rerun-if-env-changed=LITE_VOICE_NATIVE");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_OFFLINE").is_none() {
        return;
    }
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.ends_with("-linux-musl") {
        panic!("lite-voice's `offline` feature links musl archives: build for {}-unknown-linux-musl", std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default());
    }
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let dir = std::env::var_os("LITE_VOICE_NATIVE").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(format!(".cache/lite-voice-native/{NATIVE_VERSION}-{arch}-musl"))
    });
    let lib = dir.join("lib");
    if !lib.join("liblitevoice.a").is_file() {
        panic!(
            "lite-voice: no native archive at {}. Build it with voice/native/build.sh in Alpine \
             (voice/README.md) and set LITE_VOICE_NATIVE, or build without the `offline` feature.",
            dir.display()
        );
    }
    println!("cargo:rerun-if-changed={}", lib.join("liblitevoice.a").display());
    println!("cargo:rustc-link-search=native={}", lib.display());
    println!("cargo:rustc-link-lib=static=litevoice");
    println!("cargo:rustc-link-lib=static=stdc++");
    println!("cargo:rustc-link-lib=static=gcc");
    // Development builds find eSpeak NG's data in the archive.
    println!("cargo:rustc-env=LITE_VOICE_NATIVE_DIR={}", dir.display());
}
