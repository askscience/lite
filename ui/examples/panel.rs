//! Tries `lite_ui::panel` where there is no Touch Bar: `panel CARD [SECONDS]` paints a card
//! straight (a virtual machine's screen, with no compositor on it), then says what the devices
//! named "Lite test ..." do: touches, Fn, and the F keys a keyboard of ours presses.

use std::path::Path;
use std::time::{Duration, Instant};

use lite_ui::color::rgba;
use lite_ui::hosted::Hosted;
use lite_ui::panel::{self, KeyWatch, Keys, Panel, Touches, F_KEYS, KEY_FN};
use lite_ui::{strip, theme, Text};

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    theme::register(theme::BASE);
    let mut p = Panel::open(Path::new(&args[1]))?;
    p.light()?;
    let (w, h) = p.size();
    println!("panel {w}x{h}");
    let mut host = Hosted::new();
    host.resize(w, h, 1.0);
    let (mut text, ink) = (Text::new(), strip::Ink::now());
    let bar = (0.0, 0.0, w as f32, h as f32);
    if let Some(a) = host.paint(bar, |cv| {
        cv.fill(rgba(0, 0, 0, 1.0));
        strip::slider(cv, (20.0, 0.0, 400.0, strip::H), 0.6, ink.accent, &ink);
        let key = strip::Key { label: "Panel", ..Default::default() };
        key.paint(cv, &mut text, strip::key(440.0, 90.0), ink.accent, &ink);
    }) {
        p.show(host.data(), host.stride(), a)?;
    }
    // Only a part: the rest stays.
    if let Some(a) = host.paint((600.0, 0.0, 60.0, 30.0), |cv| cv.fill(rgba(255, 0, 0, 1.0))) {
        p.show(host.data(), host.stride(), a)?;
    }
    println!("painted");
    let mut ours = Keys::new("Lite test F keys", &F_KEYS)?;
    std::thread::sleep(Duration::from_millis(500));
    let mut echo = panel::devices(|n| n == "Lite test F keys").iter().find_map(|p| KeyWatch::open(p, F_KEYS[4]).ok());
    ours.tap(F_KEYS[4])?;
    std::thread::sleep(Duration::from_millis(100));
    println!("f5 {}", echo.as_mut().is_some_and(|e| e.read().is_ok_and(|r| r.is_none())));
    let mut touch = panel::devices(|n| n == "Lite test touch").iter().find_map(|p| Touches::open(p).ok());
    let mut key = panel::devices(|n| n == "Lite test keyboard").iter().find_map(|p| KeyWatch::open(p, KEY_FN).ok());
    println!("devices touch={} keyboard={}", touch.is_some(), key.is_some());
    let end = Instant::now() + Duration::from_secs(args.get(2).and_then(|s| s.parse().ok()).unwrap_or(5));
    while Instant::now() < end {
        for t in touch.as_mut().map(|t| t.read()).transpose()?.unwrap_or_default() {
            println!("{t:?}");
        }
        if let Some(on) = key.as_mut().map(|k| k.read()).transpose()?.flatten() {
            println!("fn {on}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}
