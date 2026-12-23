//! The app's message socket (`$XDG_RUNTIME_DIR/lite/lite-happywalk.sock`), which
//! lite-ui's loop keeps for the other apps: a second start, the bar's window
//! menu, the voice daemon's answers. A thread waits on it; what the game's
//! window has to handle is queued for the next frame.

use std::os::unix::net::UnixDatagram;
use std::sync::mpsc::{channel, Receiver};

use lite_ui::chrome;
use lite_voice::client::Reply;

use crate::APP;

/// Starts listening; the voice daemon's answers come out of the channel.
pub fn start() -> std::io::Result<Receiver<Reply>> {
    let path = lite_ui::app::socket_path(APP);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let _ = std::fs::remove_file(&path);
    let socket = UnixDatagram::bind(&path)?;
    let (tx, rx) = channel();
    std::thread::Builder::new().name("messages".into()).spawn(move || {
        let mut buf = vec![0u8; 8 << 10];
        while let Ok(n) = socket.recv(&mut buf) {
            let msg = String::from_utf8_lossy(&buf[..n]).into_owned();
            if msg == "show" {
                lite_core::sway::run_once(&format!("[app_id=\"^{APP}$\"] focus"));
            } else if let Some(chrome::Request::Ask { reply_to }) = chrome::request(&msg) {
                lite_core::bus::send(reply_to, &chrome::reply(APP, &[]));
            } else if let Some(reply) = Reply::parse(&msg) {
                if tx.send(reply).is_err() {
                    return;
                }
            }
        }
    })?;
    Ok(rx)
}

/// The window is closing: no socket is left behind.
pub fn stop() {
    let _ = std::fs::remove_file(lite_ui::app::socket_path(APP));
}
