//! Change notices without polling: inotify on the folder on screen, and on the
//! places drives come and go (`/dev` for a plugged stick, `/media` and
//! `/run/media/<user>` for a mount). The window polls the descriptor with its
//! other fds and reloads after a short quiet spell, so a big copy landing in
//! the folder reloads it a few times, not once per file.

use std::ffi::CString;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

const FOLDER_MASK: u32 = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM | libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE | libc::IN_ATTRIB | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;
const DRIVE_MASK: u32 = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_TO | libc::IN_MOVED_FROM;

pub struct Watch {
    fd: OwnedFd,
    folder: Option<i32>,
    drives: Vec<i32>,
}

/// What changed since the last read.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Changes {
    pub folder: bool,
    pub drives: bool,
}

impl Watch {
    pub fn new() -> Option<Watch> {
        // SAFETY: plain syscall; the result is checked.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return None;
        }
        // SAFETY: a fresh descriptor we own.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let mut w = Watch { fd, folder: None, drives: Vec::new() };
        let user = std::env::var("USER").unwrap_or_default();
        for p in ["/dev".to_string(), "/media".to_string(), format!("/run/media/{user}"), "/run/media".to_string()] {
            if let Some(wd) = w.add(Path::new(&p), DRIVE_MASK) {
                w.drives.push(wd);
            }
        }
        Some(w)
    }

    fn add(&self, path: &Path, mask: u32) -> Option<i32> {
        let c = CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: a valid C string and our descriptor.
        let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), c.as_ptr(), mask) };
        (wd >= 0).then_some(wd)
    }

    /// Watches `dir` instead of the folder before (none for Recent).
    pub fn folder(&mut self, dir: Option<&Path>) {
        if let Some(wd) = self.folder.take() {
            if !self.drives.contains(&wd) {
                // SAFETY: our descriptor and a watch it returned.
                unsafe { libc::inotify_rm_watch(self.fd.as_raw_fd(), wd) };
            }
        }
        self.folder = dir.and_then(|d| self.add(d, FOLDER_MASK));
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// Reads every pending event.
    pub fn read(&mut self) -> Changes {
        let mut out = Changes::default();
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: reading into a buffer we own.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
            let mut i = 0usize;
            let head = std::mem::size_of::<libc::inotify_event>();
            while i + head <= n as usize {
                // SAFETY: the kernel wrote whole events; read_unaligned copes with the byte buffer.
                let ev: libc::inotify_event = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(i).cast()) };
                let name = &buf[i + head..(i + head + ev.len as usize).min(n as usize)];
                let name = name.split(|b| *b == 0).next().unwrap_or(&[]);
                if Some(ev.wd) == self.folder {
                    out.folder = true;
                }
                if self.drives.contains(&ev.wd) && is_drive_name(name) {
                    out.drives = true;
                }
                i += head + ev.len as usize;
            }
        }
        out
    }
}

/// A device or mount point name worth a new drive list: `sdb1`, `mmcblk0p1`,
/// or anything under the mount roots (they are only folders).
fn is_drive_name(name: &[u8]) -> bool {
    name.starts_with(b"sd") || name.starts_with(b"mmcblk") || name.starts_with(b"sr") || name.starts_with(b"nvme") || !name.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_a_new_file() {
        let dir = std::env::temp_dir().join(format!("lite-files-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut w = Watch::new().unwrap();
        w.folder(Some(&dir));
        assert_eq!(w.read(), Changes::default());
        std::fs::write(dir.join("x"), b"1").unwrap();
        assert!(w.read().folder);
        w.folder(None);
        std::fs::write(dir.join("y"), b"1").unwrap();
        assert!(!w.read().folder);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(is_drive_name(b"sdb1") && !is_drive_name(b"tty3"));
    }
}
