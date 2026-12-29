//! lite-phone: the computer's side of the Lite app for Android.
//!
//! ```sh
//! lite-phone [file]...  # the window; the files go to the phone
//! lite-phone --daemon   # started by the session; ends at once while no phone is paired
//! lite-phone pair       # shows the code for a phone, and asks whether the number is the same
//! lite-phone ring       # the phone rings, to find it
//! lite-phone status     # what the service says of itself (JSON)
//! ```

mod allow;
mod service;
mod same;
mod small;
mod things;
mod window;

use std::os::unix::net::{UnixDatagram, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::time::Duration;

use lite_core::bus;
use service::{In, Options};

const APP: &str = "lite-phone";
const WINDOW: &str = "lite-phone-window";

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--daemon") => {
            if has_phones() {
                run();
            }
        }
        // For the window, and `pair`: runs it with no phone yet.
        Some("--service") => run(),
        Some("pair") => pair(),
        Some("ring") => std::process::exit(if bus::send(APP, "ring") { 0 } else { 1 }),
        Some("status") => println!("{}", std::fs::read_to_string(status()).unwrap_or_else(|_| "{}".into())),
        Some(a) if a.starts_with('-') => {
            eprintln!("usage: {APP} [file]... | --daemon | pair | ring | status");
            std::process::exit(2);
        }
        _ => window::run(&std::env::args_os().skip(1).map(PathBuf::from).collect::<Vec<_>>()),
    }
}

fn data() -> PathBuf {
    lite_core::paths::data_dir("phone")
}

fn runtime() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from).join("lite")
}

fn status() -> PathBuf {
    runtime().join("phone.json")
}

fn has_phones() -> bool {
    let v: serde_json::Value = std::fs::read(data().join("phone.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    v["paired"].as_array().is_some_and(|a| !a.is_empty())
}

fn run() {
    // One is enough: a second one leaves.
    if bus::send(APP, "ping") {
        return;
    }
    let path = runtime().join(format!("{APP}.sock"));
    let _ = std::fs::create_dir_all(runtime());
    let _ = std::fs::remove_file(&path);
    let sock = match UnixDatagram::bind(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{APP}: {}: {e}", path.display());
            std::process::exit(1);
        }
    };
    let (tx, rx) = channel();
    ends_with_the_session(tx.clone());
    let to = tx.clone();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        while let Ok(n) = sock.recv(&mut buf) {
            if to.send(In::Msg(String::from_utf8_lossy(&buf[..n]).trim_start().to_string())).is_err() {
                return;
            }
        }
    });
    let o = Options {
        data: data(),
        apps: lite_core::paths::data_dir("notes").parent().map(Into::into).unwrap_or_default(),
        inbox: downloads(),
        chat: runtime().join("lite-chat-far.sock"),
        status: status(),
        name: std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string(),
        way: lite_phone_link::way(),
        told: Box::new(|| {
            bus::send(WINDOW, "status");
        }),
        send: bus::send,
    };
    service::run(o, tx, rx);
    let _ = std::fs::remove_file(&path);
}

/// The compositor's socket hangs up when the session ends. Nothing is ever said on it.
fn ends_with_the_session(tx: Sender<In>) {
    let Some(d) = std::env::var_os("WAYLAND_DISPLAY").map(PathBuf::from) else { return };
    let p = if d.is_absolute() { d } else { std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_default().join(d) };
    let Ok(mut s) = UnixStream::connect(p) else { return };
    std::thread::spawn(move || {
        let _ = std::io::Read::read(&mut s, &mut [0u8; 1]);
        let _ = tx.send(In::Over);
    });
}

fn downloads() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let dirs = std::fs::read_to_string(lite_ui::theme::config_dir().with_file_name("user-dirs.dirs")).unwrap_or_default();
    let line = dirs.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR="));
    match line.map(|v| v.trim_matches('"')) {
        Some(v) if v.starts_with("$HOME/") => home.join(&v[6..]),
        Some(v) if v.starts_with('/') => v.into(),
        _ => home.join("Downloads"),
    }
}

fn start_service() {
    use std::process::{Command, Stdio};
    let me = std::env::current_exe().unwrap_or_else(|_| APP.into());
    // `sh` returns at once; the service is re-parented to init, so nobody has to reap it.
    let _ = Command::new("sh").arg("-c").arg(r#"setsid "$0" --service >/dev/null 2>&1 &"#).arg(me).stdin(Stdio::null()).status();
}

/// Pairing in a terminal.
fn pair() {
    if !bus::send(APP, "ping") {
        start_service();
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(100));
            if bus::send(APP, "ping") {
                break;
            }
        }
    }
    bus::send(APP, "show");
    let mut last = serde_json::Value::Null;
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let v: serde_json::Value = std::fs::read(status()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let p = v["pairing"].clone();
        if p == last {
            continue;
        }
        if let (Some(link), Some(code)) = (p["link"].as_str(), p["code"].as_str()) {
            print_qr(link);
            println!("{code}");
        } else if let Some(number) = p["number"].as_str() {
            println!("{}: {number}\nThe same number on the phone? [y/n]", p["name"].as_str().unwrap_or(""));
            let mut l = String::new();
            let _ = std::io::stdin().read_line(&mut l);
            bus::send(APP, if l.trim().eq_ignore_ascii_case("y") { "yes" } else { "no" });
        } else if let (Some(name), false) = (p["paired"].as_str(), last.is_null()) {
            return println!("Paired with {name}.");
        } else if let (Some(why), false) = (p["why"].as_str(), last.is_null()) {
            println!("Not paired: {why}");
            std::process::exit(1);
        }
        last = p;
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
