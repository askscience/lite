//! lite-sync: the service, and its messages from a shell.
//!
//! ```sh
//! lite-sync --daemon       # started by the session; ends at once while sync is off
//! lite-sync on             # switch sync on (and run)
//! lite-sync pair           # any message of docs/messages.md, to the one that runs
//! lite-sync join           # asks for the code the other computer (or a server) shows
//! lite-sync recover        # asks for the recovery code, and for the server's line
//! lite-sync restore history 2026-12-01   # as a server had it at the end of that day
//! lite-sync                # what it says of itself (JSON)
//! ```

use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::time::Duration;

use lite_core::bus;
use lite_sync::service::{self, Options};
use lite_sync_core::config::Config;
use lite_sync_core::items::Touched;
use lite_sync_core::status::{self, APP};
use tokio::sync::mpsc;

const BROWSER: &str = "lite-browser";

fn config_file() -> PathBuf {
    lite_core::settings::config_dir().join("sync.json")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("status") => match std::fs::read_to_string(status::path()) {
            Ok(s) => println!("{s}"),
            Err(_) => println!("{}", if Config::load(&config_file()).on { "{\"on\":true,\"running\":false}" } else { "{\"on\":false}" }),
        },
        Some("--help" | "-h") => println!("usage: lite-sync [--daemon | on | off | pair | join | yes | no | item NAME 0|1 | recover | restore NAME YYYY-MM-DD | now | ...]"),
        Some("--daemon") => {
            if Config::load(&config_file()).on {
                run();
            }
        }
        Some("on") => {
            if bus::send(APP, "ping") {
                return;
            }
            let path = config_file();
            let cfg = Config { on: true, ..Config::load(&path) };
            if let Err(e) = lite_sync_core::items::write(&path, cfg.text().as_bytes(), 0o600) {
                eprintln!("{APP}: {}: {e}", path.display());
                std::process::exit(1);
            }
            run();
        }
        Some(cmd @ ("join" | "recover")) if args.len() > 1 => {
            eprintln!("{APP}: every user of this computer can read a command line: give the code to `{APP} {cmd}` when it asks");
            std::process::exit(2);
        }
        Some(_) => {
            let mut msg = args.join(" ");
            let ask = |what: &str| {
                let mut line = String::new();
                eprint!("{what}: ");
                let _ = std::io::stdin().read_line(&mut line);
                line.trim().to_string()
            };
            if msg == "join" {
                msg = format!("join {}", ask("the code"));
            } else if msg == "recover" {
                msg = format!("recover {} {}", ask("the recovery code"), ask("what `lite-sync-server status` says for it (nothing: look on this network)"));
            }
            if !bus::send(APP, &msg) {
                eprintln!("{APP}: sync is off (`{APP} on`)");
                std::process::exit(1);
            }
        }
    }
}

/// The socket of the session's compositor: it hangs up when the session ends. Nothing is
/// ever said on it.
fn session() -> Option<std::os::unix::net::UnixStream> {
    let d = PathBuf::from(std::env::var_os("WAYLAND_DISPLAY")?);
    let p = if d.is_absolute() { d } else { PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(d) };
    std::os::unix::net::UnixStream::connect(p).ok()
}

fn run() {
    // One is enough: a second one leaves.
    if bus::send(APP, "ping") {
        return;
    }
    let path = socket();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::remove_file(&path);
    let sock = match UnixDatagram::bind(&path).and_then(|s| s.set_nonblocking(true).map(|()| s)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{APP}: {}: {e}", path.display());
            std::process::exit(1);
        }
    };
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(2).thread_keep_alive(Duration::from_millis(100)).build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("{APP}: {e}");
            std::process::exit(1);
        }
    };
    let options = Options {
        config: lite_core::settings::config_dir(),
        data: lite_core::paths::data_dir("sync"),
        browser: lite_core::paths::data_dir("browser"),
        status: status::path(),
        // Tests on one machine: nothing leaves it.
        loopback: std::env::var("LITE_SYNC_NET").is_ok_and(|v| v == "loopback"),
        certificates: None,
        // Or as if no two computers were on the same network.
        relay_only: std::env::var("LITE_SYNC_NET").is_ok_and(|v| v == "relay"),
        quiet: false,
        minute: std::env::var("LITE_SYNC_MINUTE_MS").ok().and_then(|v| v.parse().ok()).map_or(Duration::from_secs(60), |ms: u64| Duration::from_millis(ms.max(100))),
        changed: Box::new(changed),
        told: Box::new(|| {
            bus::send(bus::SETTINGS, "sync status");
        }),
        ask_browser: std::rc::Rc::new(|m| bus::send(BROWSER, m)),
        asked: Box::new(|| {
            std::thread::spawn(|| bus::send_or_start(bus::SETTINGS, "open sync lite.settings.sync.hand"));
        }),
    };
    let done = tokio::task::LocalSet::new().block_on(&rt, async move {
        let (tx, rx) = mpsc::unbounded_channel();
        let sock = tokio::net::UnixDatagram::from_std(sock)?;
        let session = session().and_then(|s| s.set_nonblocking(true).ok().and_then(|()| tokio::net::UnixStream::from_std(s).ok()));
        tokio::task::spawn_local(async move {
            // The sites whose sign-ins are handed over come in one message.
            let mut buf = vec![0u8; 128 * 1024];
            let over = async {
                match &session {
                    // Readable with nothing in it: hung up.
                    Some(s) => {
                        let _ = s.ready(tokio::io::Interest::READABLE).await;
                    }
                    None => std::future::pending().await,
                }
            };
            tokio::pin!(over);
            loop {
                tokio::select! {
                    // Dropping `tx` ends the service.
                    _ = &mut over => return,
                    n = sock.recv(&mut buf) => {
                        let Ok(n) = n else { return };
                        if tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        service::run(options, rx).await
    });
    let _ = std::fs::remove_file(&path);
    if let Err(e) = done {
        eprintln!("{APP}: {e}");
        std::process::exit(1);
    }
}

fn socket() -> PathBuf {
    status::path().with_file_name(format!("{APP}.sock"))
}

/// Files were written: the apps read them, as after a change in Settings.
fn changed(t: Touched) {
    if t.settings {
        bus::settings_changed();
    }
    if t.input {
        // A child of ours that ends at once; waited for, so none is left behind.
        std::thread::spawn(|| {
            let _ = std::process::Command::new("lite-background").arg("input").status();
        });
    }
    if t.language && !t.settings {
        bus::send(bus::SETTINGS, "reload");
    }
    if t.ai {
        bus::send(bus::CHAT, "reload");
        if !t.settings {
            bus::send(bus::SETTINGS, "reload");
        }
    }
    if t.browser {
        bus::send(BROWSER, "refresh");
    }
    // Themes are watched by every app.
}
