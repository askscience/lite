//! Whether a model fits this computer, from its size and what lite-hw reads:
//! the memory, the graphics card's own and the disk.
//!
//! The rule is a plain sum, so it can be told and checked: the file, a tenth
//! of it for the conversation, 600 MB for the engine. A model that fits the
//! graphics card whole is fast; one that needs the computer's memory too is
//! slower. What the desktop needs is left out of the count.

use serde::Serialize;

use super::gguf;

const GIB: u64 = 1 << 30;
/// The engine's own buffers.
const OVERHEAD: u64 = 600 << 20;
/// Never filled by a download.
pub const DISK_KEEP: u64 = GIB;

/// What this computer has for a model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Room {
    pub ram: u64,
    /// Memory of the graphics card the engine would use, 0 without one.
    pub vram: u64,
    pub disk_free: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    Yes,
    Tight,
    No,
}

/// Where the model would run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    /// In the graphics card's memory, whole.
    Card,
    /// In the computer's memory (with part of it on the card, if there is one).
    Memory,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Verdict {
    pub fit: Fit,
    pub place: Place,
    /// Memory it needs, bytes.
    pub need: u64,
    /// The disk is what is missing.
    pub disk: bool,
}

/// Memory a model of `size` bytes needs.
pub fn need(size: u64) -> u64 {
    size + size / 10 + OVERHEAD
}

impl Room {
    /// This machine. `card`: the engine can use the graphics card.
    pub fn here(card: bool, models: &std::path::Path) -> Room {
        let m = lite_hw::machine();
        Room { ram: m.ram, vram: if card { m.best_gpu().and_then(|g| g.vram).unwrap_or(0) } else { 0 }, disk_free: crate::strata::disk_free(models) }
    }

    /// The part of the card a model may take (the desktop has the rest).
    fn card(&self) -> u64 {
        self.vram - self.vram / 10
    }

    /// The memory a model may take: what the desktop does not need, and the card's.
    fn memory(&self) -> u64 {
        self.ram.saturating_sub((3 * GIB).min(self.ram / 2)) + self.vram * 8 / 10
    }

    /// `size`: the model's files; `missing`: what is still to download.
    pub fn judge(&self, size: u64, missing: u64) -> Verdict {
        let need = need(size);
        let disk = missing > 0 && self.disk_free < missing.saturating_add(DISK_KEEP);
        let (fit, place) = if need <= self.card() {
            (Fit::Yes, Place::Card)
        } else if need <= self.memory() / 10 * 7 {
            (Fit::Yes, Place::Memory)
        } else if need <= self.memory() {
            (Fit::Tight, Place::Memory)
        } else {
            (Fit::No, Place::Memory)
        };
        Verdict { fit: if disk { Fit::No } else { fit }, place, need, disk }
    }

    /// The conversation (tokens) the engine is started with: the longest of a
    /// few sizes that fits with the model, 4096 at the least.
    pub fn context(&self, size: u64, h: &gguf::Header) -> u32 {
        let most = if h.context == 0 { 32768 } else { h.context.min(32768) as u32 };
        let per = h.kv_per_token();
        let fits = |ctx: u32, room: u64| size + OVERHEAD + per * ctx as u64 <= room;
        let sizes = [32768u32, 16384, 8192];
        let room = if fits(8192, self.card()) { self.card() } else { self.memory() / 10 * 9 };
        sizes.into_iter().filter(|c| *c <= most).find(|c| fits(*c, room)).unwrap_or(4096.min(most))
    }
}

/// Which of the quantizations (name, verdict) to mark as recommended: the
/// best one that runs on the card, else the usual Q4 in memory, else the
/// largest smaller one that fits. Above Q6 only the size grows.
pub fn recommended(list: &[(String, Verdict)]) -> Option<usize> {
    let rank = |q: &str| gguf::bits(q);
    let usual = |q: &str| q.contains("K_M") || q.contains("K_XL") || q == "Q6_K";
    let pick = |ok: &dyn Fn(&str, &Verdict) -> bool| {
        list.iter()
            .enumerate()
            .filter(|(_, (q, v))| ok(q, v))
            // Of the same bits, the usual form, then the smaller file.
            .max_by_key(|(_, (q, v))| (rank(q), usual(q), std::cmp::Reverse(v.need)))
            .map(|(i, _)| i)
    };
    pick(&|q, v| v.fit == Fit::Yes && v.place == Place::Card && (4..=6).contains(&rank(q)))
        .or_else(|| pick(&|q, v| v.fit == Fit::Yes && rank(q) == 4))
        .or_else(|| pick(&|q, v| v.fit == Fit::Yes && rank(q) <= 6))
        .or_else(|| pick(&|q, v| v.fit == Fit::Tight && rank(q) <= 4))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gb(n: f64) -> u64 {
        (n * 1e9) as u64
    }

    fn list(r: &Room, l: &[(&str, f64)]) -> Vec<(String, Verdict)> {
        l.iter().map(|(q, s)| (q.to_string(), r.judge(gb(*s), gb(*s)))).collect()
    }

    const EIGHT_B: [(&str, f64); 7] = [("Q2_K", 3.28), ("Q3_K_M", 4.12), ("Q4_K_S", 4.80), ("Q4_K_M", 5.03), ("Q5_K_M", 5.85), ("Q6_K", 6.73), ("Q8_0", 8.71)];

    #[test]
    fn honest_about_four_machines() {
        // 8 GB card, 32 GB of memory.
        let laptop = Room { ram: 32 * GIB, vram: 8 * GIB, disk_free: gb(100.0) };
        let l = list(&laptop, &EIGHT_B);
        assert_eq!((l[3].1.fit, l[3].1.place), (Fit::Yes, Place::Card));
        assert_eq!((l[6].1.fit, l[6].1.place), (Fit::Yes, Place::Memory));
        assert_eq!(recommended(&l).map(|i| l[i].0.as_str()), Some("Q5_K_M"));
        assert_eq!(laptop.judge(gb(80.0), 0).fit, Fit::No);
        // No card, 8 GB: only the small ones are comfortable.
        let small = Room { ram: 8 * GIB, vram: 0, disk_free: gb(100.0) };
        let l = list(&small, &EIGHT_B);
        assert_eq!((l[0].1.fit, l[2].1.fit, l[6].1.fit), (Fit::Tight, Fit::No, Fit::No));
        assert_eq!(small.judge(gb(1.1), gb(1.1)).fit, Fit::Yes);
        assert_eq!(recommended(&l).map(|i| l[i].0.as_str()), Some("Q3_K_M"));
        // The netbook: 1 GB.
        let netbook = Room { ram: 1_037_946_880, vram: 0, disk_free: gb(20.0) };
        assert_eq!(netbook.judge(gb(0.3), gb(0.3)).fit, Fit::No);
        assert_eq!(recommended(&list(&netbook, &EIGHT_B)), None);
        // A full disk is a no of its own, and none for a model that is there.
        let full = Room { disk_free: gb(5.5), ..laptop };
        let v = full.judge(gb(5.03), gb(5.03));
        assert!(v.fit == Fit::No && v.disk);
        assert_eq!(full.judge(gb(5.03), 0).fit, Fit::Yes);
    }

    #[test]
    fn the_conversation_follows_the_memory() {
        // Qwen3 8B: 36 layers, 8 key heads of 128: 144 KB a token.
        let h = gguf::Header { context: 40960, layers: 36, kv_heads: 8, head_dim: 128, ..Default::default() };
        assert_eq!(h.kv_per_token(), 147_456);
        let r = Room { ram: 32 * GIB, vram: 8 * GIB, disk_free: 0 };
        assert_eq!(r.context(gb(5.03), &h), 8192);
        assert_eq!(r.context(gb(18.5), &h), 32768);
        assert_eq!(Room { ram: 4 * GIB, ..Room::default() }.context(gb(2.0), &h), 4096);
        assert_eq!(r.context(gb(1.0), &gguf::Header { context: 2048, ..h }), 2048);
    }
}
