//! lite-touchbar: the Touch Bar of a MacBook Pro as a part of Lite (docs/touchbar.md).
//!
//! `lite-touchbar` runs it on the panel, `--window` in a strip at the bottom of the screen,
//! `--keys` is the system's service for Fn and F1 to F12, `shots FOLDER` draws pictures.

mod controls;
mod demo;
mod keys;
mod live;
mod view;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--keys") => {
            if let Err(e) = keys::serve() {
                eprintln!("lite-touchbar --keys: {e}");
                std::process::exit(1);
            }
        }
        Some("shots") => {
            lite_core::theme::init();
            demo::shots(args.get(1).map_or(".", String::as_str));
        }
        what => {
            // The session starts it everywhere.
            if what.is_none() && !live::there() {
                return;
            }
            lite_core::theme::init();
            live::run(what == Some("--window"));
        }
    }
}
