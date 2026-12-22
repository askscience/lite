//! Starting the engine and answering it.
//!
//! The engine gets the path of a Unix socket in the private runtime folder
//! (`OORBIT_SOCKET`) and connects once; the file goes as soon as it has. Every
//! message is a line of JSON (see `game/host.gd`): requests with an id, replies
//! with the same id, and the desktop's context, sent first and again when the
//! theme changes. One thread serves everything and sleeps in `poll`; it ends
//! when the engine does.
//!
//! An engine that ends before it ever connected found no usable graphics
//! driver; one that says it draws on the processor would play at a few frames a
//! second. Both get [`lite_games::notice`]: what is missing, how to fix it, and
//! another try.

use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use lite_games::{graphics, notice};
use lite_ui::{chrome, i18n, theme};
use rustix::event::{poll, PollFd, PollFlags};
use serde_json::{json, Value};

use crate::routes::Game;
use crate::store::Store;
use crate::APP;

/// The engine's folder: `LITE_OORBIT_ENGINE`, else `<prefix>/lib/lite/oorbit`
/// of the running program. It holds the engine, `oorbit`, and the game's
/// data, `oorbit.pck`, which Godot finds by the engine's own name.
fn engine_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("LITE_OORBIT_ENGINE") {
        return PathBuf::from(d);
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.parent()?.join("lib/lite/oorbit")))
        .unwrap_or_else(|| PathBuf::from("/usr/lib/lite/oorbit"))
}

/// What the game knows of the desktop.
fn context(store: &Store) -> Value {
    json!({ "context": {
        "locale": i18n::language(),
        "mode": if lite_ui::icon::is_dark(theme::current().color("palette.panel")) { "dark" } else { "light" },
        "prefs": store.prefs(),
        "strings": {
            "close": i18n::t("common.close"),
            "fullscreen": i18n::t("ctx.fullscreen"),
            "restore": i18n::t("ctx.exitFullscreen"),
        },
    }})
}

fn send(stream: &mut UnixStream, v: &Value) -> bool {
    let mut line = v.to_string();
    line.push('\n');
    stream.write_all(line.as_bytes()).is_ok()
}

/// One line from the engine, and the answer to it.
fn reply(game: &Game, line: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(line).ok()?;
    let path = v["path"].as_str()?;
    let reply = game.answer(path, &v["body"]);
    // The desktop widget shows the same planet.
    if matches!(path, "found" | "action" | "reset") {
        lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
    }
    Some(json!({ "id": v["id"], "reply": reply }))
}

/// The graphics card's name, in the line with which the engine tells it.
fn card(line: &[u8]) -> Option<String> {
    // The first line it sends, and a short one: the rest are not read twice.
    if line.len() > 512 {
        return None;
    }
    let v: Value = serde_json::from_slice(line).ok()?;
    (v["path"] == "card").then(|| v["body"].as_str().map(str::to_string))?
}

fn start(dir: &Path, socket: &Path) -> std::io::Result<Child> {
    let engine = dir.join("oorbit");
    let mut c = Command::new(&engine);
    c.args(["--display-driver", "wayland", "--rendering-driver", "opengl3"]);
    // More for the engine, for tests: `--audio-driver Dummy`.
    if let Ok(more) = std::env::var("LITE_OORBIT_ARGS") {
        c.args(more.split_whitespace());
    }
    c.env("OORBIT_SOCKET", socket);
    // Without a driver Godot looks for a dialog program to say so in English:
    // that is this program's to say.
    c.env("PATH", "/nonexistent");
    // SAFETY: prctl is async-signal-safe. The engine never outlives this
    // program, which holds its planet.
    unsafe {
        c.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    c.spawn().map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", engine.display())))
}

/// Runs the game; the exit code.
pub fn run() -> i32 {
    if lite_core::bus::send(APP, "show") {
        return 0;
    }
    lite_core::theme::init();
    chrome::load_strings();
    let store = Store::user();
    crate::import::first_start(&store);
    let game = Game::new(store);
    let mut software = std::env::var_os(lite_games::SOFTWARE_OK).is_some();
    loop {
        let trouble = match serve(&game, software) {
            Ok(End::Played(code)) => return code,
            Ok(End::NoCard) => false,
            Ok(End::Software) => true,
            Err(e) => {
                eprintln!("{APP}: {e}");
                return 1;
            }
        };
        let who = notice::Game { name: "Oorbit", app: APP };
        if notice::show(who, graphics::look(trouble)) == notice::Choice::Close {
            return 1;
        }
        // "Play anyway"; after a fix, a new try asks again.
        software |= trouble;
    }
}

/// How a run of the engine ended.
enum End {
    /// It drew the game; its exit code.
    Played(i32),
    /// It could not draw at all.
    NoCard,
    /// It draws on the processor, and nobody said that is fine.
    Software,
}

fn serve(game: &Game, software: bool) -> std::io::Result<End> {
    let bus_path = lite_ui::app::socket_path(APP);
    let dir = bus_path.parent().map(Path::to_path_buf).unwrap_or_default();
    std::fs::create_dir_all(&dir)?;
    let _ = std::fs::remove_file(&bus_path);
    let bus = UnixDatagram::bind(&bus_path)?;
    bus.set_nonblocking(true)?;
    let game_path = dir.join(format!("{APP}-game.{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&game_path);
    let listener = UnixListener::bind(&game_path)?;
    let watcher = theme::Watcher::new();

    let result = start(&engine_dir(), &game_path).and_then(|mut child| {
        let code = serve_child(game, software, &bus, &listener, &game_path, watcher.as_ref(), &mut child);
        let _ = child.kill();
        let _ = child.wait();
        code
    });
    let _ = std::fs::remove_file(&game_path);
    let _ = std::fs::remove_file(&bus_path);
    result
}

#[allow(clippy::too_many_arguments)]
fn serve_child(game: &Game, software: bool, bus: &UnixDatagram, listener: &UnixListener, game_path: &Path, watcher: Option<&theme::Watcher>, child: &mut Child) -> std::io::Result<End> {
    let pid = rustix::process::Pid::from_child(child);
    let ended: OwnedFd = rustix::process::pidfd_open(pid, rustix::process::PidfdFlags::empty())?;
    let mut stream: Option<UnixStream> = None;
    let mut pending: Vec<u8> = Vec::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let (bus_ready, end_ready, game_ready, theme_ready) = {
            let game_fd = stream.as_ref().map(|s| s.as_fd()).unwrap_or_else(|| listener.as_fd());
            let mut fds = vec![PollFd::new(bus, PollFlags::IN), PollFd::new(&ended, PollFlags::IN), PollFd::from_borrowed_fd(game_fd, PollFlags::IN)];
            let watch_fd = watcher.map(|w| w.fd());
            if let Some(fd) = watch_fd {
                fds.push(PollFd::from_borrowed_fd(fd, PollFlags::IN));
            }
            match poll(&mut fds, -1) {
                Err(rustix::io::Errno::INTR) => continue,
                r => r?,
            };
            let on = |i: usize| fds.get(i).is_some_and(|f| !f.revents().is_empty());
            (on(0), on(1), on(2), on(3))
        };
        if end_ready {
            let status = child.wait()?;
            return Ok(match (stream.is_some() || status.success(), status.code()) {
                (true, code) => End::Played(code.unwrap_or(1)),
                (false, _) => End::NoCard,
            });
        }
        if bus_ready {
            while let Ok(n) = bus.recv(&mut buf) {
                message(&String::from_utf8_lossy(&buf[..n]));
            }
        }
        if theme_ready && watcher.is_some_and(|w| w.changed()) && theme::reload() {
            if let Some(s) = &mut stream {
                send(s, &context(&game.store));
            }
        }
        if !game_ready {
            continue;
        }
        let Some(s) = &mut stream else {
            let (mut s, _) = listener.accept()?;
            let _ = std::fs::remove_file(game_path);
            send(&mut s, &context(&game.store));
            stream = Some(s);
            continue;
        };
        match s.read(&mut buf) {
            // The engine is leaving: its end comes next.
            Ok(0) | Err(_) => {
                let status = child.wait()?;
                return Ok(End::Played(status.code().unwrap_or(1)));
            }
            Ok(n) => pending.extend_from_slice(&buf[..n]),
        }
        while let Some(end) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            if !software && card(&line).is_some_and(|c| lite_games::is_software(&c)) {
                return Ok(End::Software);
            }
            if let Some(r) = reply(game, &String::from_utf8_lossy(&line)) {
                send(s, &r);
            }
        }
    }
}

/// A message from another program: a second start, the bar.
fn message(msg: &str) {
    match msg {
        "show" => {
            lite_core::sway::run_once(&format!("[app_id=\"^{APP}$\"] focus"));
        }
        _ => {
            if let Some(chrome::Request::Ask { reply_to }) = chrome::request(msg) {
                lite_core::bus::send(reply_to, &chrome::reply(APP, &[]));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_gets_a_reply_with_its_id() {
        let dir = tempfile::tempdir().unwrap();
        let g = Game::new(Store::at(dir.path().to_path_buf()));
        let r = reply(&g, r#"{"id": 4, "path": "state", "body": null}"#).unwrap();
        assert_eq!(r["id"], 4);
        assert_eq!(r["reply"]["success"], true);
        assert_eq!(reply(&g, r#"{"id": 5, "path": "nowhere"}"#).unwrap()["reply"]["success"], false);
        assert!(reply(&g, "garbage").is_none());
        assert_eq!(card(br#"{"id":1,"path":"card","body":"llvmpipe (LLVM 19.1.7, 256 bits)"}"#).as_deref(), Some("llvmpipe (LLVM 19.1.7, 256 bits)"));
        assert_eq!(card(br#"{"id":1,"path":"state","body":null}"#), None);
        reply(&g, r#"{"id": 6, "path": "pref", "body": {"key": "oorbit.muted", "value": "1"}}"#).unwrap();
        assert_eq!(context(&g.store)["context"]["prefs"]["oorbit.muted"], "1");
    }
}
