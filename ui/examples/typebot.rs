//! Types a line into the window with the keyboard, for tests in a headless sway:
//! `cargo run -p lite-ui --example typebot -- "text" [enter]`. Real key codes, unlike
//! wtype's. Never in the live session.

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let text = a.first().cloned().unwrap_or_default();
    let mut t = lite_ui::typing::Typer::connect(&text).expect("a virtual keyboard");
    std::thread::sleep(std::time::Duration::from_millis(200));
    t.text(&text);
    if a.get(1).is_some_and(|e| e == "enter") {
        t.enter(false);
    }
    let _ = t.dispatch();
    std::thread::sleep(std::time::Duration::from_millis(400));
}
