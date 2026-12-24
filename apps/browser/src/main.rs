//! lite-browser: the web browser of Lite. Qt WebEngine draws the pages; the
//! chrome (tabs, address bar, menus, panels, start page) is drawn by lite-ui
//! into buffers the Qt shell shows (docs: apps/browser/README.md).

mod bar;
mod ffi;
mod graphic;
mod home;
mod login;
mod mcp;
mod page;
mod pictures;
mod popups;
mod state;
mod tone;
mod worker;

use std::path::PathBuf;
use std::sync::Arc;

use lite_browser_core::host::PluginCtx;
use lite_browser_core::widevine;
use lite_ui::i18n;

pub const APP: &str = "lite-browser";

/// The browser's store (history, bookmarks, settings, passwords), schema ready.
pub fn open_store() -> Arc<PluginCtx> {
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let ctx = PluginCtx::open(&dir.join("browser.db"));
    ctx.ensure_schema();
    ctx
}

pub fn data_dir() -> PathBuf {
    lite_core::paths::data_dir("browser")
}

/// Protected content (Widevine) is on.
pub fn drm_enabled() -> bool {
    widevine::enabled(&widevine::base_dir())
}

/// The bookmarks widget reads its data again.
pub fn bus_refresh_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/// Something that syncs changed here ("bookmarks", "history", "passwords"): lite-sync, when
/// it runs, looks at the database.
pub fn bus_changed(item: &str) {
    lite_core::bus::send("lite-sync", &format!("browser {item}"));
}

/// What the command line names: a file here is an address too.
fn address(arg: &str) -> String {
    if arg.starts_with('/') || (lite_core::open::scheme(arg).is_none() && std::path::Path::new(arg).is_file()) {
        return lite_core::open::file_url(&lite_core::open::arg_path(arg));
    }
    arg.to_string()
}

/// Opens a downloaded file with its usual app, detached (nothing to reap).
pub fn open_file(path: &str) {
    lite_core::open::later(path);
}

fn downloads_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into()));
    // xdg-user-dirs, when set up, names the folder in the user's language.
    if let Ok(s) = std::fs::read_to_string(home.join(".config/user-dirs.dirs")) {
        for line in s.lines() {
            if let Some(v) = line.strip_prefix("XDG_DOWNLOAD_DIR=") {
                let v = v.trim_matches('"').replace("$HOME", &home.to_string_lossy());
                if !v.is_empty() {
                    return PathBuf::from(v);
                }
            }
        }
    }
    home.join("Downloads")
}

/// No render node: Chromium would fall back to SwiftShader, slower than its
/// own software path.
fn software() -> bool {
    if std::env::var_os("LITE_BROWSER_SOFTWARE").is_some() {
        return true;
    }
    !std::path::Path::new("/dev/dri/renderD128").exists()
}

fn dark_theme() -> bool {
    let c = lite_ui::theme::current().color("palette.panel");
    0.2126 * c.red() + 0.7152 * c.green() + 0.0722 * c.blue() < 0.5
}

/// Chromium's switches for this machine. They go on Qt's command line after
/// `--webEngineArgs`, each one whole (a Widevine path may hold spaces).
fn chromium_flags(minimal: bool, software: bool) -> Vec<String> {
    let mut f: Vec<String> = Vec::new();
    // Pages follow the Lite theme (prefers-color-scheme): 0 dark, 1 light.
    f.push(format!("--blink-settings=preferredColorScheme={}", if dark_theme() { 0 } else { 1 }));
    if minimal {
        // One renderer for every site, a smaller V8 heap and fewer raster threads.
        f.push("--renderer-process-limit=1".into());
        f.push("--enable-low-end-device-mode".into());
        f.push("--num-raster-threads=1".into());
        f.push("--disable-features=BackForwardCache".into());
    }
    if software {
        f.push("--disable-gpu".into());
        f.push("--disable-gpu-compositing".into());
    }
    // Single process saves one more process, but a crashing page takes the
    // window with it, so it is opt-in.
    if std::env::var_os("LITE_BROWSER_SINGLE_PROCESS").is_some() {
        f.push("--single-process".into());
    }
    if drm_enabled() {
        let base = widevine::base_dir();
        if let Some(v) = widevine::installed(&base) {
            let lib = base.join(v).join("_platform_specific/linux_x64/libwidevinecdm.so");
            f.push(format!("--widevine-path={}", lib.display()));
        }
    }
    f
}

fn main() {
    // `lite-browser --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    // `lite-browser --render-graphic …`: a graphic of a video, for lite-capture.
    if std::env::args().nth(1).as_deref() == Some(graphic::FLAG) {
        std::process::exit(graphic::run());
    }
    // `lite-browser [url | open <url> | search <words>]`: one window; a second
    // start hands its request to the running one.
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    let msg = match args.first().map(String::as_str) {
        Some("open" | "search" | "find" | "zoom" | "print" | "raise") => args.join(" "),
        Some(url) => format!("open {}", address(url)),
        None => "raise".to_string(),
    };
    if lite_core::bus::send(APP, &msg) {
        return;
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));

    let ctx = open_store();
    let minimal = lite_hw::machine().is_minimal();
    let software = software();
    let startup: Vec<String> = match args.first().map(String::as_str) {
        Some("open" | "search") if args.len() > 1 => vec![args[1..].join(" ")],
        Some(u) if !matches!(u, "open" | "search" | "raise" | "find" | "zoom" | "print") => vec![address(u)],
        _ => Vec::new(),
    };
    let data = data_dir();
    let downloads = downloads_dir();
    let flags = chromium_flags(minimal, software);
    if std::env::var_os("LITE_BROWSER_DEBUG").is_some() {
        eprintln!("{APP}: minimal={minimal} software={software} frame={} radius={} flags={}", lite_ui::app::window_frame(), lite_ui::hosted::frame_radius(), flags.join(" "));
    }
    ffi::install(state::Browser::new(ctx, data.clone(), downloads.clone(), minimal, startup));
    let c = |s: &str| std::ffi::CString::new(s).unwrap_or_default();
    let (d, dl, fl, id) = (c(&data.to_string_lossy()), c(&downloads.to_string_lossy()), c(""), c(APP));
    let (title, ua) = (c(&i18n::t("lite.browser.name")), c(""));
    let cfg = ffi::Config {
        data_dir: d.as_ptr(),
        downloads_dir: dl.as_ptr(),
        chromium_flags: fl.as_ptr(),
        app_id: id.as_ptr(),
        title: title.as_ptr(),
        width: 1100,
        height: 760,
        software: software as i32,
        ua_suffix: ua.as_ptr(),
        frame: lite_ui::app::window_frame() as i32,
        radius: lite_ui::hosted::frame_radius() as i32,
    };
    std::process::exit(ffi::run(&cfg, &flags));
}
