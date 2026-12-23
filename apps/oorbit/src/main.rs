//! lite-oorbit: Oorbit, a slow planet game.
//!
//! The game LiteAura shows in a web view runs natively here, in two programs:
//!
//! - **this one** (static, the same on every distribution) holds the planet,
//!   its rules ([`oorbit_sim`]), its file, Laura's chronicle and the desktop's
//!   language and theme;
//! - **the engine**, Godot with the game's data, in `lib/lite/oorbit`, draws
//!   the planet and asks this one for everything over a Unix socket
//!   ([`link`]), with the routes LiteAura's window used ([`routes`]).
//!
//! `lite-oorbit` starts the engine and ends with it. A second start brings
//! the running window forward. `--widgets` is the desktop widget, `--import`
//! takes the planet over from LiteAura.

mod import;
mod laura;
mod link;
mod routes;
mod store;
mod widget;

pub const APP: &str = "lite-oorbit";

const USAGE: &str = "usage: lite-oorbit [show | --widgets | --import [SHINY_DB]]";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("show") => std::process::exit(link::run()),
        Some("--widgets") => widget::run(),
        Some("--import") => std::process::exit(import::command(args.get(1).map(std::path::Path::new))),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}
