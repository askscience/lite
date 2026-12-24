//! Wakes up when a file that syncs is written, replaced or deleted.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;

use tokio::io::unix::AsyncFd;

pub struct Watch {
    fd: AsyncFd<OwnedFd>,
}

impl Watch {
    /// Watches `config` and its `themes`, which are made when missing.
    pub fn new(config: &Path) -> std::io::Result<Watch> {
        use std::os::unix::ffi::OsStrExt;
        let themes = config.join("themes");
        std::fs::create_dir_all(&themes)?;
        // SAFETY: a new descriptor of our own, checked below.
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: just made, owned by nobody else.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        for dir in [config, &themes] {
            let c = std::ffi::CString::new(dir.as_os_str().as_bytes())?;
            // SAFETY: a valid descriptor and a C string that lives through the call.
            if unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c.as_ptr(), libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_MOVED_FROM | libc::IN_DELETE) } < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        // SAFETY: the descriptor is owned by the `OwnedFd` that goes in, and stays open with it.
        let fd = unsafe { AsyncFd::register_with_interest(fd, tokio::io::Interest::READABLE) }.map_err(|e| e.into_parts().1)?;
        Ok(Watch { fd })
    }

    /// Waits for the next change of one of the files.
    pub async fn changed(&self) -> std::io::Result<()> {
        loop {
            let mut ready = self.fd.readable().await?;
            let mut buf = [0u8; 4096];
            let mut ours = false;
            // SAFETY: reads into a buffer of that size.
            while let n @ 1.. = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) } {
                ours |= concerns(&buf[..n as usize]);
            }
            ready.clear_ready();
            if ours {
                return Ok(());
            }
        }
    }
}

/// Whether one of the events names a file that syncs. Temporary files, the clipboard's,
/// other apps' settings wake nobody further.
fn concerns(mut events: &[u8]) -> bool {
    const HEAD: usize = std::mem::size_of::<libc::inotify_event>();
    while events.len() >= HEAD {
        let len = u32::from_ne_bytes(events[12..16].try_into().expect("four")) as usize;
        let Some(name) = events.get(HEAD..HEAD + len) else { return true };
        let name = name.split(|b| *b == 0).next().unwrap_or_default();
        let conf = [&b"settings.conf"[..], b"input.conf", b"language"].contains(&name);
        if conf || (name.ends_with(b".json") && !matches!(name, b"sync.json" | b"voice.json" | b"mcp.json" | b"mcp-tokens.json")) {
            return true;
        }
        events = &events[HEAD + len..];
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_that_sync_wake_it() {
        let dir = tempfile::tempdir().unwrap();
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let w = Watch::new(dir.path()).unwrap();
            let wait = std::time::Duration::from_millis(200);
            std::fs::write(dir.path().join("chat.conf"), "x").unwrap();
            std::fs::write(dir.path().join("mcp.json"), "x").unwrap();
            std::fs::write(dir.path().join("mcp-tokens.json"), "x").unwrap();
            assert!(tokio::time::timeout(wait, w.changed()).await.is_err());
            std::fs::write(dir.path().join("chat.conf"), "x").unwrap();
            std::fs::write(dir.path().join("settings.conf"), "x").unwrap();
            assert!(tokio::time::timeout(wait, w.changed()).await.is_ok());
            std::fs::write(dir.path().join("ai.json"), "x").unwrap();
            assert!(tokio::time::timeout(wait, w.changed()).await.is_ok());
            std::fs::write(dir.path().join("themes/a.json"), "x").unwrap();
            assert!(tokio::time::timeout(wait, w.changed()).await.is_ok());
            std::fs::remove_file(dir.path().join("themes/a.json")).unwrap();
            assert!(tokio::time::timeout(wait, w.changed()).await.is_ok());
        });
    }
}
