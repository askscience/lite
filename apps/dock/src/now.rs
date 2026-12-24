//! What plays, at the right end of the strip: Lite Music's player through its messages,
//! else a player on the session bus ([`lite_sys::media`]); its cover melting into the
//! strip (in plain greys a small square), made on a thread when the track changes.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use lite_core::bus;
use lite_sys::media::{self, Do, Track};
use lite_ui::tiny_skia::Pixmap;

/// Where the cover is cut in height: a little under the middle.
const CUT: f32 = 0.62;
/// From its right edge, the part of the cover that is whole; the rest fades out.
const WHOLE: f32 = 0.38;

/// A cover at a size in device pixels, with its corners: those of its right end, or all
/// of them for one that does not melt.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    source: String,
    size: (u32, u32),
    radius: u32,
    melts: bool,
}

type Made = (Key, Option<Pixmap>);

#[derive(Default)]
pub struct Now {
    lite: Option<Track>,
    other: Arc<Mutex<Option<Track>>>,
    shown: Option<Track>,
    wanted: Option<Key>,
    cover: Option<(Key, Rc<Pixmap>)>,
    made: Arc<Mutex<Option<Made>>>,
    /// The cover that could not be read.
    failed: Option<String>,
}

impl Now {
    /// Asks the players that run (once the dock's socket is there for the answer).
    pub fn start(&self) {
        // One that starts later tells the dock by itself.
        bus::send(media::PLAYER, "state");
        media::follow(self.other.clone(), || {
            bus::send(bus::DOCK, "media");
        });
    }

    pub fn track(&self) -> Option<&Track> {
        self.shown.as_ref()
    }

    /// A `player <json>` message (without the word). True when what shows changed.
    pub fn player(&mut self, json: &str) -> bool {
        self.lite = media::lite(json);
        // A cover that was not there may be now.
        if self.failed.take().is_some() {
            self.wanted = None;
        }
        self.refresh()
    }

    /// Looks at the players again. True when what shows changed.
    pub fn refresh(&mut self) -> bool {
        let other = self.other.lock().ok().and_then(|o| o.clone());
        let now = media::pick(self.lite.as_ref(), other.as_ref());
        let changed = now != self.shown;
        self.shown = now;
        changed
    }

    /// Pause or go on.
    pub fn toggle(&mut self) {
        if let Some(t) = &self.shown {
            media::act(&t.source, Do::Toggle, bus::send);
            // A player that is gone plays nothing.
            if t.source == media::Source::Lite && !bus::send(media::PLAYER, "state") {
                self.lite = None;
            }
        }
    }

    /// Opens Lite Music when it is the one that plays.
    pub fn open(&self) {
        if self.shown.as_ref().is_some_and(|t| t.source == media::Source::Lite) {
            bus::send_or_start("lite-music", "show");
        }
    }

    /// The track has a cover to show (it may still be on its way).
    pub fn has_cover(&self) -> bool {
        self.shown.as_ref().is_some_and(|t| !t.cover.is_empty() && self.failed.as_deref() != Some(&t.cover))
    }

    /// The cover, as made for the last [`Now::want`].
    pub fn cover(&self) -> Option<&Pixmap> {
        self.cover.as_ref().filter(|(k, _)| self.shown.as_ref().is_some_and(|t| t.cover == k.source)).map(|(_, p)| &**p)
    }

    /// Has the cover made for a place of `size` device pixels with corners of `radius`,
    /// if it is not already; `melts`: into the strip, towards its left. `cover` comes back
    /// as a message.
    pub fn want(&mut self, size: (u32, u32), radius: u32, melts: bool) {
        let Some(source) = self.shown.as_ref().map(|t| t.cover.clone()).filter(|c| !c.is_empty()) else {
            (self.cover, self.wanted) = (None, None);
            return;
        };
        let key = Key { source, size, radius, melts };
        if self.wanted.as_ref() == Some(&key) {
            return;
        }
        self.wanted = Some(key.clone());
        let out = self.made.clone();
        std::thread::spawn(move || {
            let pm = file_of(&key.source).and_then(|f| lite_ui::image::cover_file(&f, key.size.0, key.size.1, CUT)).map(|mut pm| {
                if key.melts {
                    melt(&mut pm, key.radius as f32);
                } else {
                    lite_ui::canvas::round_corners(&mut pm, key.radius as f32);
                }
                pm
            });
            if let Ok(mut o) = out.lock() {
                *o = Some((key, pm));
            }
            bus::send(bus::DOCK, "cover");
        });
    }

    /// Takes the cover that was made. True when it is the one wanted.
    pub fn take(&mut self) -> bool {
        let Some((key, pm)) = self.made.lock().ok().and_then(|mut o| o.take()) else { return false };
        if self.wanted.as_ref() != Some(&key) {
            return false;
        }
        self.failed = pm.is_none().then(|| key.source.clone());
        self.cover = pm.map(|p| (key, Rc::new(p)));
        true
    }
}

/// The file of a cover: itself, or for one from the network the small copy Lite Music
/// keeps of what it shows (its `covers.rs`). The dock never goes to the network.
fn file_of(source: &str) -> Option<PathBuf> {
    if source.starts_with('/') {
        return Some(source.into());
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in source.bytes() {
        hash = (hash ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".cache/lite/music/thumbs").join(format!("{hash:016x}"))).filter(|f| f.is_file())
}

/// Fades `pm` out towards its left and cuts the corners of its right end.
fn melt(pm: &mut Pixmap, radius: f32) {
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let fade: Vec<f32> = (0..w).map(|x| ((x as f32 + 0.5) / (w as f32 * (1.0 - WHOLE))).min(1.0)).collect();
    for (y, line) in pm.data_mut().chunks_exact_mut(w * 4).enumerate() {
        let fy = y as f32 + 0.5;
        let v = radius - fy.min(h as f32 - fy);
        for (x, p) in line.chunks_exact_mut(4).enumerate() {
            let u = x as f32 + 0.5 - (w as f32 - radius);
            let mut k = fade[x];
            if u > 0.0 && v > 0.0 {
                k *= (radius + 0.5 - (u * u + v * v).sqrt()).clamp(0.0, 1.0);
            }
            if k < 1.0 {
                p.iter_mut().for_each(|c| *c = (*c as f32 * k + 0.5) as u8);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cover_melts_into_the_strip() {
        let mut pm = Pixmap::new(124, 62).unwrap();
        pm.data_mut().fill(255);
        melt(&mut pm, 22.0);
        let a = |x: usize, y: usize| pm.data()[(y * 124 + x) * 4 + 3];
        assert!(a(0, 31) < 4);
        assert!((120..136).contains(&a(38, 31)), "{}", a(38, 31));
        assert_eq!((a(77, 31), a(123, 31)), (255, 255));
        // The strip's round corners, right only.
        assert_eq!((a(123, 0), a(123, 61)), (0, 0));
        assert!(a(0, 0) == a(0, 31));
    }

    #[test]
    fn what_shows_follows_the_player() {
        let mut n = Now::default();
        assert!(n.player(r#"{"state":"playing","title":"Song","artist":"Band","cover":"/none.jpg"}"#));
        assert!(!n.player(r#"{"state":"playing","title":"Song","artist":"Band","cover":"/none.jpg","position":3}"#));
        assert_eq!(n.track().unwrap().title, "Song");
        assert!(n.has_cover() && n.cover().is_none(), "on its way");
        // One that cannot be read leaves no hole in the strip.
        let key = Key { source: "/none.jpg".into(), size: (1, 1), radius: 0, melts: true };
        n.wanted = Some(key.clone());
        *n.made.lock().unwrap() = Some((key, None));
        assert!(n.take() && !n.has_cover());
        // Paused it stays, to go on; stopped it is gone.
        assert!(n.player(r#"{"state":"paused","title":"Song","artist":"Band"}"#));
        assert!(n.player(r#"{"state":"stopped"}"#));
        assert!(n.track().is_none());
    }
}
