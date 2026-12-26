//! `lite-touchbar --keys`, a small service of the system: it alone reads the built-in
//! keyboard, and says only whether Fn is held; it alone may press keys, and only F1 to F12.
//! The bar, which belongs to the user, gets no more than that: a user who could read the
//! keyboard could read every password typed on it.
//!
//! It also passes the panel on. While no bar of ours is there (the login screen, a bar that
//! ended) tiny-dfr shows its F keys; when one comes tiny-dfr is stopped, for only one program
//! at a time can draw on a panel.

use std::fs::Permissions;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Duration;

use lite_ui::panel::{self, KeyWatch, Keys, F_KEYS, KEY_FN};

/// In the service's own folder, which only the `video` group may enter.
const SOCKET: &str = "/run/lite-touchbar/keys";

/// The bar's end.
pub struct Fn {
    stream: UnixStream,
}

impl Fn {
    pub fn connect() -> Option<Fn> {
        let stream = UnixStream::connect(SOCKET).ok()?;
        stream.set_nonblocking(true).ok()?;
        Some(Fn { stream })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.stream.as_fd()
    }

    /// Whether Fn is held, when it changed; an error when the service is gone.
    pub fn read(&mut self) -> io::Result<Option<bool>> {
        let mut b = [0u8; 32];
        match self.stream.read(&mut b) {
            Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => Ok(Some(b[n - 1] == b'1')),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Another program has the panel: asks for it.
    pub fn take_panel(&mut self) {
        let _ = self.stream.write_all(&[0]);
    }

    /// Presses F1 to F12.
    pub fn press(&mut self, n: u8) {
        let _ = self.stream.write_all(&[n]);
    }
}

fn others_bar(show: bool) {
    let what = if show { "start" } else { "stop" };
    // Stopping is waited for: then the panel is free. Where there is none it does nothing.
    let _ = std::process::Command::new("systemctl").args([what, if show { "--no-block" } else { "--quiet" }, "tiny-dfr.service"]).stderr(std::process::Stdio::null()).status();
}

fn keyboards() -> Vec<KeyWatch> {
    let names = |n: &str| n.contains("Apple Internal Keyboard");
    panel::devices(names).iter().filter_map(|p| KeyWatch::open(p, KEY_FN).ok()).collect()
}

pub fn serve() -> io::Result<()> {
    let mut keys = Keys::new("Lite Touch Bar", &F_KEYS)?;
    let _ = std::fs::remove_file(SOCKET);
    let listener = UnixListener::bind(SOCKET)?;
    std::fs::set_permissions(SOCKET, Permissions::from_mode(0o660))?;
    let mut boards = keyboards();
    let mut bars: Vec<UnixStream> = Vec::new();
    loop {
        // After a sleep the keyboard is another device.
        if boards.is_empty() {
            std::thread::sleep(Duration::from_secs(1));
            boards = keyboards();
            continue;
        }
        let ready = panel::wait(&std::iter::once(listener.as_fd()).chain(boards.iter().map(KeyWatch::fd)).chain(bars.iter().map(|b| b.as_fd())).collect::<Vec<_>>());
        let (of_boards, of_bars) = ready[1..].split_at(boards.len());
        let (of_boards, of_bars) = (of_boards.to_vec(), of_bars.to_vec());
        let mut said = None;
        let mut i = 0;
        boards.retain_mut(|b| {
            i += 1;
            if !of_boards[i - 1] {
                return true;
            }
            let r = b.read();
            said = r.as_ref().ok().copied().flatten().or(said);
            r.is_ok()
        });
        if boards.is_empty() {
            said = Some(false);
        }
        let before = bars.len();
        let mut i = 0;
        bars.retain_mut(|b| {
            i += 1;
            if !of_bars[i - 1] {
                return true;
            }
            let mut buf = [0u8; 16];
            match b.read(&mut buf) {
                Ok(n) if n > 0 => {
                    if buf[..n].contains(&0) {
                        others_bar(false);
                    }
                    for k in buf[..n].iter().filter_map(|k| F_KEYS.get(usize::from(*k).wrapping_sub(1))) {
                        let _ = keys.tap(*k);
                    }
                    true
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => true,
                _ => false,
            }
        });
        if let Some(on) = said {
            bars.retain_mut(|b| b.write_all(if on { b"1" } else { b"0" }).is_ok());
        }
        if before > 0 && bars.is_empty() {
            others_bar(true);
        }
        if ready[0] {
            if let Ok((s, _)) = listener.accept() {
                // One bar for each user logged in; more is a mistake.
                if bars.len() < 8 && s.set_nonblocking(true).is_ok() {
                    bars.push(s);
                }
            }
        }
    }
}
