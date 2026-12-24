//! Builds the Qt shell (qt/shell.cpp) against the system's Qt 6 WebEngine.
//!
//! Qt WebEngine cannot be linked statically or for musl from glibc, so this
//! one app is built on each distribution against its own Qt (docs/packaging.md,
//! "lite-browser"). Without Qt 6 WebEngine's development files the app still
//! builds, as the MCP server and the core only (`--mcp` works, the window says
//! it needs Qt WebEngine): the workspace keeps building on the static musl
//! pipeline. `LITE_BROWSER_NO_QT=1` forces that; `LITE_BROWSER_REQUIRE_QT=1`
//! (packaging/browser/build.sh) makes a missing Qt an error instead.

fn main() {
    println!("cargo:rerun-if-changed=qt/shell.cpp");
    println!("cargo:rerun-if-changed=qt/graphic.cpp");
    println!("cargo:rerun-if-changed=qt/shell.h");
    println!("cargo:rerun-if-env-changed=LITE_BROWSER_NO_QT");
    println!("cargo:rerun-if-env-changed=LITE_BROWSER_REQUIRE_QT");
    println!("cargo:rustc-check-cfg=cfg(lite_qt)");
    if std::env::var_os("LITE_BROWSER_NO_QT").is_some() {
        return;
    }
    const MODULES: &[&str] = &["Qt6Core", "Qt6Network", "Qt6Gui", "Qt6Widgets", "Qt6Quick", "Qt6WebEngineCore", "Qt6WebEngineWidgets"];
    let mut includes = Vec::new();
    let mut libs = Vec::new();
    let mut paths = Vec::new();
    for m in MODULES {
        match pkg_config::Config::new().cargo_metadata(false).probe(m) {
            Ok(lib) => {
                includes.extend(lib.include_paths);
                libs.extend(lib.libs);
                paths.extend(lib.link_paths);
            }
            Err(e) => {
                if std::env::var_os("LITE_BROWSER_REQUIRE_QT").is_some() {
                    panic!("lite-browser: {m} not found ({e}) and LITE_BROWSER_REQUIRE_QT is set");
                }
                println!("cargo:warning=lite-browser: {m} not found ({e}); building without the window");
                return;
            }
        }
    }
    let mut build = cc::Build::new();
    build.cpp(true).std("c++17").file("qt/shell.cpp").file("qt/graphic.cpp").include("qt").flag_if_supported("-fPIC").flag_if_supported("-Wno-deprecated-declarations");
    for i in &includes {
        build.include(i);
    }
    build.compile("lite_browser_qt");
    for p in &paths {
        println!("cargo:rustc-link-search=native={}", p.display());
    }
    libs.sort();
    libs.dedup();
    for l in &libs {
        println!("cargo:rustc-link-lib={l}");
    }
    println!("cargo:rustc-link-lib=stdc++");
    println!("cargo:rustc-cfg=lite_qt");
}
