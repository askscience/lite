//! lite-touchbar: the Touch Bar of a MacBook Pro as a part of Lite (docs/touchbar.md).

mod demo;
mod view;

fn main() {
    lite_core::theme::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("shots") {
        demo::shots(args.get(1).map_or(".", String::as_str));
    }
}
