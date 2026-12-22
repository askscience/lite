//! Whether this machine can run an app: Lite's tiers (lite-hw) against the
//! tier an app names (`Lite::tier`), and the memory AppStream says it needs.

use crate::index::Entry;

/// How an app fits the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Fine,
    /// Runs, but the catalogue recommends more memory than there is.
    Slow,
    /// Needs a stronger machine: marked, and left out of the home shelves.
    TooWeak,
}

/// The machine, as the store needs it: its tier (1 minimal .. 4 gpu, as
/// [`crate::index::tier_code`]) and its memory in MiB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Machine {
    pub tier: u8,
    pub ram_mib: u32,
}

impl Machine {
    /// This machine, through lite-hw (probed once; call it on a worker).
    pub fn probe() -> Machine {
        let m = lite_hw::machine();
        let tier = match m.tier {
            lite_hw::Tier::Minimal => 1,
            lite_hw::Tier::Mid => 2,
            lite_hw::Tier::Strong => 3,
            lite_hw::Tier::Gpu => 4,
        };
        Machine { tier, ram_mib: (m.ram >> 20) as u32 }
    }

    /// Whether what `e` lacks here is a graphics card (`Lite::tier` gpu): the
    /// store then says so instead of asking for a stronger computer.
    pub fn needs_gpu(&self, e: &Entry) -> bool {
        e.tier == 4 && self.tier < 4
    }

    pub fn fit(&self, e: &Entry) -> Fit {
        if (e.tier > 0 && e.tier > self.tier) || (e.mem > 0 && self.ram_mib > 0 && e.mem > self.ram_mib) {
            Fit::TooWeak
        } else if e.rec_mem > 0 && self.ram_mib > 0 && e.rec_mem > self.ram_mib {
            Fit::Slow
        } else {
            Fit::Fine
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits() {
        let netbook = Machine { tier: 1, ram_mib: 1000 };
        let mut e = Entry::default();
        assert_eq!(netbook.fit(&e), Fit::Fine);
        e.tier = 3;
        assert_eq!(netbook.fit(&e), Fit::TooWeak);
        assert!(!netbook.needs_gpu(&e));
        e.tier = 4;
        assert!(netbook.needs_gpu(&e) && netbook.fit(&e) == Fit::TooWeak);
        e.tier = 0;
        e.mem = 2048;
        assert_eq!(netbook.fit(&e), Fit::TooWeak);
        e.mem = 0;
        e.rec_mem = 2048;
        assert_eq!(netbook.fit(&e), Fit::Slow);
        let desktop = Machine { tier: 4, ram_mib: 32000 };
        e.tier = 4;
        assert_eq!(desktop.fit(&e), Fit::Fine);
        assert!(!desktop.needs_gpu(&e));
    }
}
