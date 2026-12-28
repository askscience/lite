//! `lite-phone`: for now a trial in a terminal. It shows the code, asks for the number,
//! keeps what the phone sends in ~/Downloads, and sends files to it.
//!
//! - `lite-phone`: listens; `pair`, `yes`, `no`, `send FILE`, `forget`, `quit` on stdin.

use std::io::BufRead;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use lite_phone_link::{Ask, Device, Engine, News, Source, Way};

fn main() {
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    let file = std::env::var_os("XDG_DATA_HOME").map_or(home.join(".local/share"), PathBuf::from).join("lite/phone/phone.json");
    let inbox = std::env::var_os("LITE_PHONE_INBOX").map_or(home.join("Downloads"), PathBuf::from);
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string();
    let devices = Arc::new(Mutex::new(Vec::<Device>::new()));
    let seen = devices.clone();
    let engine = Engine::start(file, inbox, name, Way::default(), move |n| {
        match &n {
            News::Devices { devices, .. } => *seen.lock().expect("no panic inside") = devices.clone(),
            News::Code { link, .. } => print_qr(link),
            _ => {}
        }
        println!("{}", serde_json::to_string(&n).unwrap_or_default());
    });
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let first = devices.lock().expect("no panic inside").first().map(|d| d.id);
        match line.trim().split_once(' ').unwrap_or((line.trim(), "")) {
            ("pair", _) => engine.ask(Ask::Show),
            ("yes", _) => engine.ask(Ask::Answer { yes: true }),
            ("no", _) => engine.ask(Ask::Answer { yes: false }),
            ("send", path) => {
                if let Some(to) = first {
                    let path = PathBuf::from(path);
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    engine.ask(Ask::Send { to, name, source: Source::Path(path), tag: 0 });
                }
            }
            ("forget", _) => first.into_iter().for_each(|id| engine.ask(Ask::Forget { id })),
            ("quit", _) => return,
            _ => {}
        }
    }
}

/// Two rows of the code in one line of text, dark on light.
fn print_qr(text: &str) {
    let Some(m) = tsassist::qr_matrix(text) else { return };
    let w = m.width as isize;
    let dark = |x: isize, y: isize| (0..w).contains(&x) && (0..w).contains(&y) && m.is_dark(x as usize, y as usize);
    for y in (-2..w + 2).step_by(2) {
        let row: String = (-2..w + 2)
            .map(|x| match (dark(x, y), dark(x, y + 1)) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                _ => ' ',
            })
            .collect();
        println!("\x1b[30;107m{row}\x1b[0m");
    }
}
