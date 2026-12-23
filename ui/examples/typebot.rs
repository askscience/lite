//! Types into the window with the keyboard, for tests in a headless sway:
//! `cargo run -p lite-ui --example typebot -- "text" [enter]`. Real key codes, unlike
//! wtype's. `typebot --lines CHARS` stays, as a keyboard that is plugged in, and
//! types each line of stdin (`text ...`, `enter`, `down CODE` and `up CODE` to hold an
//! evdev key), answering `ok`; CHARS are all the characters it will type. Never in the live session.

use std::io::BufRead;
use std::time::Duration;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.first().is_some_and(|x| x == "--lines") {
        let mut t = lite_ui::typing::Typer::connect(a.get(1).map_or("", String::as_str)).expect("a virtual keyboard");
        for l in std::io::stdin().lock().lines().map_while(Result::ok) {
            match l.split_once(' ') {
                Some(("text", s)) => t.text(s),
                Some((way @ ("down" | "up"), key)) => t.hold(key.parse().expect("a key code"), way == "down"),
                _ if l == "enter" => t.enter(false),
                _ => {}
            }
            let _ = t.dispatch();
            println!("ok");
        }
        return;
    }
    let text = a.first().cloned().unwrap_or_default();
    let mut t = lite_ui::typing::Typer::connect(&text).expect("a virtual keyboard");
    std::thread::sleep(Duration::from_millis(200));
    t.text(&text);
    if a.get(1).is_some_and(|e| e == "enter") {
        t.enter(false);
    }
    let _ = t.dispatch();
    std::thread::sleep(Duration::from_millis(400));
}
