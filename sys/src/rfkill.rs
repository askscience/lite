//! Radio switches (rfkill): whether Wi-Fi and Bluetooth are blocked, by software
//! or by a hardware switch, and turning them on and off.
//!
//! The state is read from `/sys/class/rfkill` (readable by everyone). Changes are
//! events on `/dev/rfkill`, which most systems let users read: [`Watch`] holds it
//! open for a poll loop. Blocking a radio writes `/dev/rfkill` when the user may
//! (group `netdev` or a seat ACL), else asks the session's root helper
//! (`lite-powerctl rfkill block|unblock wlan|bluetooth`, see [`crate::helper`]).

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Radio {
    Wlan,
    Bluetooth,
}

impl Radio {
    pub fn name(self) -> &'static str {
        match self {
            Radio::Wlan => "wlan",
            Radio::Bluetooth => "bluetooth",
        }
    }

    /// The kernel's `RFKILL_TYPE_*`.
    fn kind(self) -> u8 {
        match self {
            Radio::Wlan => 1,
            Radio::Bluetooth => 2,
        }
    }
}

/// The switches of one kind: present, blocked by software, blocked by hardware.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct State {
    pub present: bool,
    pub soft: bool,
    pub hard: bool,
}

impl State {
    /// On: present and not blocked.
    pub fn on(&self) -> bool {
        self.present && !self.soft && !self.hard
    }
}

/// The state of every switch of `radio` (any one blocked counts as blocked).
pub fn state(radio: Radio) -> State {
    state_in(std::path::Path::new("/sys/class/rfkill"), radio)
}

pub fn state_in(dir: &std::path::Path, radio: Radio) -> State {
    let mut s = State::default();
    let Ok(rd) = std::fs::read_dir(dir) else { return s };
    for e in rd.flatten() {
        let p = e.path();
        let read = |f: &str| std::fs::read_to_string(p.join(f)).unwrap_or_default().trim().to_string();
        if read("type") != radio.name() {
            continue;
        }
        s.present = true;
        s.soft |= read("soft") == "1";
        s.hard |= read("hard") == "1";
    }
    s
}

/// Blocks or unblocks every switch of `radio`: directly when allowed, else
/// through the root helper. Err with the reason when neither works.
pub fn set_blocked(radio: Radio, blocked: bool) -> Result<(), String> {
    // struct rfkill_event { u32 idx; u8 type, op, soft, hard; }: op 3 = CHANGE_ALL.
    let mut ev = [0u8; 8];
    ev[4] = radio.kind();
    ev[5] = 3;
    ev[6] = blocked as u8;
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open("/dev/rfkill") {
        if f.write_all(&ev).is_ok() {
            return Ok(());
        }
    }
    crate::helper::run(&["rfkill", if blocked { "block" } else { "unblock" }, radio.name()])
}

/// `/dev/rfkill` held open: readable when any switch changes.
pub struct Watch {
    f: File,
}

impl Watch {
    pub fn open() -> Option<Watch> {
        let f = std::fs::OpenOptions::new().read(true).custom_flags_nonblock().open("/dev/rfkill").ok()?;
        Some(Watch { f })
    }

    /// Reads the waiting events; true when there was at least one.
    pub fn drain(&mut self) -> bool {
        let mut buf = [0u8; 256];
        let mut any = false;
        while let Ok(n) = self.f.read(&mut buf) {
            if n == 0 {
                break;
            }
            any = true;
        }
        any
    }
}

impl AsFd for Watch {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.f.as_fd()
    }
}

trait NonBlock {
    fn custom_flags_nonblock(&mut self) -> &mut Self;
}

impl NonBlock for std::fs::OpenOptions {
    fn custom_flags_nonblock(&mut self) -> &mut Self {
        use std::os::unix::fs::OpenOptionsExt;
        self.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_switches_from_sysfs() {
        let dir = std::env::temp_dir().join(format!("lite-sys-rfkill-{}", std::process::id()));
        for (n, t, soft, hard) in [("rfkill0", "wlan", "0", "0"), ("rfkill1", "bluetooth", "1", "0"), ("rfkill2", "wlan", "0", "1")] {
            let d = dir.join(n);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("type"), format!("{t}\n")).unwrap();
            std::fs::write(d.join("soft"), soft).unwrap();
            std::fs::write(d.join("hard"), hard).unwrap();
        }
        let w = state_in(&dir, Radio::Wlan);
        assert_eq!(w, State { present: true, soft: false, hard: true });
        assert!(!w.on());
        let b = state_in(&dir, Radio::Bluetooth);
        assert!(b.present && b.soft && !b.on());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!state_in(&dir, Radio::Wlan).present);
    }
}
