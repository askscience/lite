//! Where everything on the dock's strip is: numbers only, no drawing.
//!
//! From the left: the assistant's field, the apps, what plays. The sizes are those of
//! the 62 px strip with 26 px icons; the other dock sizes are the same strip made
//! larger or smaller. When the screen is too narrow for all of it, the music's title
//! goes first, then the space around the icons and the assistant's end get narrower, and
//! last the whole strip gets smaller.

use lite_ui::R;

/// The strip's height, its corners and the space under it.
pub const HEIGHT: f32 = 62.0;
pub const BOTTOM: f32 = 14.0;
/// An icon, and the space at each side of it.
pub const ICON: f32 = 26.0;
const PAD: f32 = 11.0;
const PAD_NARROW: f32 = 8.0;
/// The assistant's end.
const ASSISTANT: f32 = 172.0;
const ASSISTANT_NARROW: f32 = 120.0;
/// The name of the app in use: its widest, and the space before it.
pub const NAME_MAX: f32 = 130.0;
pub const NAME_GAP: f32 = 10.0;
/// What plays: the space before the title, the title's widest, and the cover's end with
/// the button on it, as large as an icon, its middle this far from the strip's end.
const NOW_LEAD: f32 = 12.0;
const BUTTON: f32 = ICON;
const BUTTON_AT: f32 = 38.0;
pub const TITLE_MAX: f32 = 190.0;
pub const COVER: f32 = 124.0;
const COVER_ROOM: f32 = 120.0;
/// The same without a cover: the button by itself.
const BARE_ROOM: f32 = 50.0;
const BARE_BUTTON_AT: f32 = 29.0;
/// In plain greys: the assistant's end, the cover (a small square), what is over, under
/// and to the right of it, and the end it needs.
const PLAIN_ASSISTANT: f32 = 150.0;
pub const PLAIN_COVER: f32 = 46.0;
pub const PLAIN_COVER_AT: (f32, f32) = (9.0, 8.0);
pub const PLAIN_COVER_RADIUS: f32 = 12.0;
const PLAIN_COVER_ROOM: f32 = 66.0;
/// The space left free at each side of the screen.
const EDGE: f32 = 10.0;
/// Screens as narrow as these lose the title, and have the icons closer.
const NO_TITLE: f32 = 1240.0;
const NARROW: f32 = 1100.0;

/// What is on the strip.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Content {
    pub assistant: bool,
    pub apps: usize,
    /// The widest name an app may show, before the cut at [`NAME_MAX`].
    pub name: f32,
    pub music: Option<Music>,
    /// Plain greys: a cover that does not melt, a shorter field.
    pub plain: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Music {
    /// The width of the title and the artist.
    pub title: f32,
    pub cover: bool,
}

/// The sizes chosen for a screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strip {
    /// How large everything is: 1 for the 62 px strip.
    pub k: f32,
    pub assistant: f32,
    pub pad: f32,
    /// The music's end and how wide its title may be (0: no title).
    pub music: f32,
    pub title: f32,
    pub cover: bool,
    /// From the strip's end to the middle of the button.
    button: f32,
}

impl Strip {
    /// The strip of `size` (1 for the usual one) for `c` on a screen `screen` wide.
    /// `title`: whether the music's title may show at all.
    pub fn fit(c: &Content, size: f32, screen: f32, title: bool) -> Strip {
        let near = screen <= NARROW;
        let room = screen - 2.0 * EDGE;
        // What is given up, one thing after the other.
        let mut s = Strip::new(c, size, near, false, title && screen > NO_TITLE);
        for (near, short) in [(near, false), (true, false), (true, true)] {
            if s.widest(c) <= room {
                return s;
            }
            s = Strip::new(c, size, near, short, false);
        }
        let w = s.widest(c);
        if w > room {
            // The names' text follows the size too, so one step is enough.
            s = Strip::new(c, size * room / w, true, true, false);
        }
        s
    }

    /// `near`: the icons closer; `short`: the assistant's end shorter.
    fn new(c: &Content, k: f32, near: bool, short: bool, title: bool) -> Strip {
        let cover = c.music.is_some_and(|m| m.cover);
        let title = c.music.filter(|_| title).map_or(0.0, |m| m.title.min(TITLE_MAX) * k);
        let music = match c.music {
            None => 0.0,
            Some(_) => {
                let end = match (cover, c.plain) {
                    (false, _) => BARE_ROOM,
                    (true, true) => PLAIN_COVER_ROOM,
                    (true, false) => COVER_ROOM,
                };
                title + (NOW_LEAD + end) * k
            }
        };
        Strip {
            k,
            assistant: match c.assistant {
                false => 0.0,
                true if short => ASSISTANT_NARROW * k,
                true if c.plain => PLAIN_ASSISTANT * k,
                true => ASSISTANT * k,
            },
            pad: if near { PAD_NARROW } else { PAD } * k,
            music,
            title,
            cover,
            button: k * match (cover, c.plain) {
                (false, _) => BARE_BUTTON_AT,
                (true, true) => PLAIN_COVER_AT.0 + PLAIN_COVER / 2.0,
                (true, false) => BUTTON_AT,
            },
        }
    }

    /// The width of an app without its name.
    pub fn cell(&self) -> f32 {
        ICON * self.k + 2.0 * self.pad
    }

    /// What an app's name adds to it: `open` goes from 0 to 1, `text` is the name's
    /// width at the strip's size.
    pub fn name(&self, open: f32, text: f32) -> f32 {
        (NAME_GAP * open + (text / self.k).min(NAME_MAX * open)) * self.k
    }

    /// The width with one name open.
    pub fn widest(&self, c: &Content) -> f32 {
        let ends = self.assistant + self.music;
        // A strip of bare icons keeps its round corners clear.
        let bare = if self.assistant == 0.0 { PAD_NARROW * self.k } else { 0.0 } + if self.music == 0.0 { PAD_NARROW * self.k } else { 0.0 };
        ends + bare + c.apps as f32 * self.cell() + if c.apps > 0 { self.name(1.0, c.name * self.k) } else { 0.0 }
    }

    /// The places on a strip whose apps' names add `names` to them, with its left end at
    /// 0 and its top at 0.
    pub fn places(&self, names: &[f32]) -> Places {
        let h = HEIGHT * self.k;
        let mut x = if self.assistant == 0.0 { PAD_NARROW * self.k } else { self.assistant };
        let apps = names
            .iter()
            .map(|n| {
                let r = (x, 0.0, self.cell() + n, h);
                x += r.2;
                r
            })
            .collect();
        let now = (x, 0.0, self.music, h);
        let side = BUTTON * self.k;
        let button = (x + self.music - self.button - side / 2.0, (h - side) / 2.0, side, side);
        let title = x + NOW_LEAD * self.k;
        x += if self.music == 0.0 { PAD_NARROW * self.k } else { self.music };
        Places { width: x, assistant: (0.0, 0.0, self.assistant, h), apps, now, button, title }
    }
}

/// Where the parts are, from the strip's top left corner.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places {
    pub width: f32,
    pub assistant: R,
    pub apps: Vec<R>,
    pub now: R,
    pub button: R,
    /// Where the music's title starts.
    pub title: f32,
}

/// Where the pinned app at `from`, dragged until its middle is at `x`, comes to stand.
/// `middles`: those of the pinned apps now.
pub fn drop_at(middles: &[f32], from: usize, x: f32) -> usize {
    let mut to = from;
    while to + 1 < middles.len() && x > middles[to + 1] {
        to += 1;
    }
    while to > 0 && x < middles[to - 1] {
        to -= 1;
    }
    to
}

/// Puts `id` where `other` is in the person's list; apps that are not installed stay
/// beside their neighbours.
pub fn reorder(pins: &mut Vec<String>, id: &str, other: &str) {
    let (Some(from), Some(to)) = (pins.iter().position(|p| p == id), pins.iter().position(|p| p == other)) else { return };
    let id = pins.remove(from);
    pins.insert(to, id);
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANY: Content = Content { assistant: true, apps: 13, name: 48.0, music: Some(Music { title: 79.0, cover: true }), plain: false };

    #[test]
    fn the_mockup_at_its_sizes() {
        // 1536 wide: everything, as in dock-dark.png.
        let s = Strip::fit(&MANY, 1.0, 1536.0, true);
        assert_eq!((s.assistant, s.cell(), s.k), (172.0, 48.0, 1.0));
        assert_eq!(s.music, 12.0 + 79.0 + 120.0);
        assert_eq!(s.widest(&MANY), 172.0 + 13.0 * 48.0 + 58.0 + 211.0);
        // Narrower than 1240 the title goes, than 1100 the icons come closer.
        let s = Strip::fit(&MANY, 1.0, 1200.0, true);
        assert_eq!((s.title, s.assistant, s.music), (0.0, 172.0, 132.0));
        let s = Strip::fit(&MANY, 1.0, 1024.0, true);
        assert_eq!((s.title, s.assistant, s.cell(), s.k), (0.0, 172.0, 42.0, 1.0));
        // With more apps than that the assistant's end gets shorter, then all smaller.
        let more = |apps| Strip::fit(&Content { apps, ..MANY }, 1.0, 1024.0, true);
        assert_eq!((more(16).assistant, more(16).k), (120.0, 1.0));
        assert!(more(20).k < 1.0);
        // With the chat open there is no title either.
        assert_eq!(Strip::fit(&MANY, 1.0, 1536.0, false).title, 0.0);
    }

    #[test]
    fn plain_greys_are_shorter() {
        let c = Content { plain: true, ..MANY };
        let s = Strip::fit(&c, 1.0, 1536.0, true);
        assert_eq!((s.assistant, s.music), (150.0, 12.0 + 79.0 + 66.0));
        let bare = Content { music: Some(Music { title: 79.0, cover: false }), ..c };
        assert_eq!(Strip::fit(&bare, 1.0, 1536.0, true).music, 12.0 + 79.0 + 50.0);
    }

    #[test]
    fn it_always_fits() {
        for screen in [320.0, 480.0, 800.0, 1024.0, 1366.0] {
            for apps in [0, 1, 13, 30] {
                for size in [36.0 / 44.0, 1.0, 52.0 / 44.0] {
                    let c = Content { apps, ..MANY };
                    let s = Strip::fit(&c, size, screen, true);
                    assert!(s.widest(&c) <= screen - 19.9, "{apps} apps on {screen}");
                    assert!(s.k <= size);
                }
            }
        }
    }

    #[test]
    fn places_follow_each_other() {
        let s = Strip::fit(&MANY, 1.0, 1536.0, true);
        let mut names = vec![0.0; 13];
        names[0] = s.name(1.0, 48.0);
        let p = s.places(&names);
        assert_eq!(p.width, s.widest(&MANY));
        assert_eq!(p.apps[0], (172.0, 0.0, 106.0, 62.0));
        assert_eq!(p.apps[1].0, 278.0);
        assert_eq!(p.now.0 + p.now.2, p.width);
        assert_eq!(p.button, (p.width - 51.0, 18.0, 26.0, 26.0));
        // Alone, the apps keep off the round corners.
        let bare = Strip::fit(&Content { apps: 2, ..Content::default() }, 1.0, 1536.0, true).places(&[0.0, 0.0]);
        assert_eq!((bare.apps[0].0, bare.width), (8.0, 112.0));
    }

    #[test]
    fn a_name_opens_like_the_mockup() {
        let s = Strip::fit(&MANY, 1.0, 1536.0, true);
        assert_eq!(s.name(0.0, 48.0), 0.0);
        // The space for it grows to 130 px; a short name is there before the end.
        assert_eq!(s.name(0.2, 48.0), 28.0);
        assert_eq!(s.name(0.5, 48.0), 53.0);
        assert_eq!(s.name(1.0, 400.0), 140.0);
    }

    #[test]
    fn dragging_changes_the_order() {
        let mid = [20.0, 60.0, 100.0, 140.0];
        assert_eq!(drop_at(&mid, 1, 70.0), 1);
        assert_eq!(drop_at(&mid, 1, 101.0), 2);
        assert_eq!(drop_at(&mid, 1, 900.0), 3);
        assert_eq!(drop_at(&mid, 3, 0.0), 0);
        let list = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let mut pins = list("a gone b c");
        reorder(&mut pins, "a", "b");
        assert_eq!(pins, list("gone b a c"));
        reorder(&mut pins, "c", "b");
        assert_eq!(pins, list("gone c b a"));
        reorder(&mut pins, "c", "nobody");
        assert_eq!(pins, list("gone c b a"));
    }
}
