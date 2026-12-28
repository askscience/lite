//! What a Lite app needs around it on a phone.
//!
//! lite-ui speaks Wayland to whatever shows its windows. On a phone that is this small
//! compositor, inside the Android app: it has one screen and shows one window on all of
//! it, the newest. So an app runs there as it is on a computer: the same program, drawn by
//! the same lite-ui in its layout for narrow windows.
//!
//! - The picture of the window goes to a [`Screen`] (on Android a `Surface`), only the
//!   part that changed, at the phone's own pixels.
//! - Fingers, typed text and the back gesture come in as a [`Do`].
//! - What the phone has to do (open its keyboard, take a copied text) goes out as a
//!   [`News`].
//!
//! The app is a program of its own, a child of the Android app: one that crashes takes
//! nothing with it, and it ends when this side goes away. Nothing here is specific to
//! Android: `examples/phone.rs` shows an app without a phone.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

mod comp;
mod size;

pub use size::fit;

/// Where the window's picture goes.
pub trait Screen: Send {
    /// Shows `px` (RGBA rows of `stride` bytes, `w` by `h`), of which only `part`
    /// (x, y, w, h) changed since the last call that returned true. False: there is
    /// nothing to show it on now, or it needs all of it; [`Do::Repaint`] asks again.
    fn show(&mut self, px: &[u8], stride: usize, w: u32, h: u32, part: (u32, u32, u32, u32)) -> bool;
}

/// What happens on the phone.
#[derive(Clone, Debug)]
pub enum Do {
    /// The window's size in pixels, pixels for each point, and pictures a second.
    Size { w: u32, h: u32, scale: f32, hz: f32 },
    /// Finger `id` came down, moved or went up, in pixels.
    Down { id: i32, x: f32, y: f32 },
    Move { id: i32, x: f32, y: f32 },
    Up { id: i32 },
    /// The system took the fingers for itself.
    Cancel,
    /// The keyboard typed this.
    Text(String),
    /// A key by its evdev code ([`lite_ui::keys::code`]), with Control or Shift.
    Key { code: u32, ctrl: bool, shift: bool },
    /// The clipboard of the phone holds a text now, or none. The text itself is asked for
    /// ([`News::Paste`]) when somebody pastes: reading it shows a notice on Android.
    Clip(bool),
    /// The answer to [`News::Paste`].
    Paste(String),
    /// Whether the window can be seen: out of sight it draws nothing.
    Seen(bool),
    /// The screen is new: show all of the picture.
    Repaint,
    /// The back gesture: Escape, which leaves what is open in the window. When nothing was,
    /// the window closes.
    Back,
    /// Close the window, as its close button does.
    Close,
}

/// What the app does.
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// The first picture of a window is on the screen.
    Shown,
    /// The colours (0xRRGGBB) at the top and at the foot of the picture changed: for the
    /// parts of the screen around it, under the clock and behind the gesture bar.
    Edges(u32, u32),
    /// Somebody wants to write (or no more): the phone's keyboard.
    Write(bool),
    /// The app copied a text.
    Copied(String),
    /// The app pastes: answer with [`Do::Paste`].
    Paste,
    /// The last window closed, or the app ended.
    Gone,
}

/// The app's side of the phone, for as long as this lives.
pub struct Shell {
    to: Sender<Do>,
    wake: Arc<std::io::PipeWriter>,
    socket: PathBuf,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Shell {
    /// Waits for an app on the socket `path` (its folder must exist).
    pub fn open(path: PathBuf, screen: Box<dyn Screen>, news: Box<dyn FnMut(News) + Send>) -> std::io::Result<Shell> {
        let (to, from): (Sender<Do>, Receiver<Do>) = mpsc::channel();
        let (pipe, wake) = std::io::pipe()?;
        rustix::fs::fcntl_setfl(&pipe, rustix::fs::OFlags::NONBLOCK)?;
        rustix::fs::fcntl_setfl(&wake, rustix::fs::OFlags::NONBLOCK)?;
        let door = comp::door(&path)?;
        let wake = Arc::new(wake);
        let bell = wake.clone();
        let thread = std::thread::Builder::new().name("lite-window".into()).spawn(move || comp::run(door, from, pipe, bell, screen, news))?;
        Ok(Shell { to, wake, socket: path, thread: Some(thread) })
    }

    pub fn tell(&self, what: Do) {
        let _ = self.to.send(what);
        // A full pipe wakes the other side as well.
        let _ = std::io::Write::write(&mut &*self.wake, &[1]);
    }

    /// The environment for the app: where its window goes, its files (below `files`), the
    /// icons and the fonts, which are in `assets`.
    pub fn env(&self, files: &std::path::Path, assets: &std::path::Path) -> Vec<(&'static str, PathBuf)> {
        vec![
            ("WAYLAND_DISPLAY", self.socket.clone()),
            ("LITE_UI_PHONE", "1".into()),
            ("HOME", files.join("home")),
            ("XDG_RUNTIME_DIR", files.join("run")),
            ("XDG_DATA_HOME", files.join("home/.local/share")),
            ("XDG_CONFIG_HOME", files.join("home/.config")),
            ("XDG_CACHE_HOME", files.join("home/.cache")),
            ("TMPDIR", files.join("run")),
            ("LITE_ICONS_DIR", assets.join("icons")),
            ("LITE_UI_FONT_DIR", assets.join("fonts")),
            ("LITE_I18N_DIR", assets.join("i18n")),
        ]
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let (to, _) = mpsc::channel();
        // The thread ends when nobody can tell it anything.
        drop(std::mem::replace(&mut self.to, to));
        let _ = std::io::Write::write(&mut &*self.wake, &[1]);
        if let Some(t) = self.thread.take().filter(|t| t.thread().id() != std::thread::current().id()) {
            let _ = t.join();
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// How long after a tap a text field that takes the focus was meant by it.
const MEANT: Duration = Duration::from_millis(900);
/// How long an app has to answer the back gesture with another picture.
const ANSWER: Duration = Duration::from_millis(250);
