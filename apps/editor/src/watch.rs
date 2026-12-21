//! Change notices without polling (LiteAura polls the open files every 3 s):
//! inotify on the folders of the open files. Saves are atomic renames, so the
//! folder sees them; the window then compares each tab's modification time
//! with the one it read, after a short quiet spell.

use std::collections::HashMap;
use std::ffi::CString;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

const MASK: u32 = libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_MOVED_FROM | libc::IN_DELETE | libc::IN_CREATE | libc::IN_ATTRIB;

pub struct Watch {
    fd: OwnedFd,
    dirs: HashMap<PathBuf, i32>,
}

impl Watch {
    pub fn new() -> Option<Watch> {
        // SAFETY: plain syscall; the result is checked.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return None;
        }
        // SAFETY: a fresh descriptor we own.
        Some(Watch { fd: unsafe { OwnedFd::from_raw_fd(raw) }, dirs: HashMap::new() })
    }

    /// Watches exactly the folders in `dirs`.
    pub fn set<'a>(&mut self, dirs: impl Iterator<Item = &'a Path>) {
        let want: Vec<PathBuf> = dirs.map(Path::to_path_buf).collect();
        let gone: Vec<PathBuf> = self.dirs.keys().filter(|d| !want.contains(d)).cloned().collect();
        for d in gone {
            if let Some(wd) = self.dirs.remove(&d) {
                // SAFETY: our descriptor and a watch it returned.
                unsafe { libc::inotify_rm_watch(self.fd.as_raw_fd(), wd) };
            }
        }
        for d in want {
            if self.dirs.contains_key(&d) {
                continue;
            }
            let Ok(c) = CString::new(d.as_os_str().as_bytes()) else { continue };
            // SAFETY: a valid C string and our descriptor.
            let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), c.as_ptr(), MASK) };
            if wd >= 0 {
                self.dirs.insert(d, wd);
            }
        }
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// Reads every pending event; true when a file changed (the notices of a
    /// removed watch do not count).
    pub fn read(&mut self) -> bool {
        let mut any = false;
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: reading into a buffer we own.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
            // Each event: wd (i32), mask (u32), cookie (u32), len (u32), name.
            let mut at = 0;
            while at + 16 <= n as usize {
                let mask = u32::from_ne_bytes([buf[at + 4], buf[at + 5], buf[at + 6], buf[at + 7]]);
                let len = u32::from_ne_bytes([buf[at + 12], buf[at + 13], buf[at + 14], buf[at + 15]]) as usize;
                if mask & libc::IN_IGNORED == 0 {
                    any = true;
                }
                at += 16 + len;
            }
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_a_save() {
        let dir = std::env::temp_dir().join(format!("lite-editor-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut w = Watch::new().unwrap();
        w.set([dir.as_path()].into_iter());
        assert!(!w.read());
        std::fs::write(dir.join("a.txt"), "1").unwrap();
        assert!(w.read());
        w.set(std::iter::empty());
        std::fs::write(dir.join("a.txt"), "2").unwrap();
        assert!(!w.read());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
