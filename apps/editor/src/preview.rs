//! The Markdown preview beside the text (LiteAura renders it as HTML on the
//! server; here `lite_ui::markdown` makes a `lite_ui::richtext` document of the
//! source). It is built again a moment after the typing stops, and only while it shows.

use std::time::{Duration, Instant};

use lite_ui::markdown::parse;
use lite_ui::richtext::{self, Colors, Doc, Layout};
use lite_ui::scroll::Scroll;
use lite_ui::text::Metrics;
use lite_ui::R;

/// The pause after typing before the preview follows.
const DELAY: Duration = Duration::from_millis(150);
/// A longer source is not previewed (it would cost too much on a netbook).
pub const MAX_SOURCE: usize = 1024 * 1024;

#[derive(Default)]
pub struct Preview {
    pub doc: Doc,
    pub lay: Layout,
    pub scroll: Scroll,
    /// The source and width the layout was made for.
    key: Option<(u64, String, f32, f32)>,
    due: Option<Instant>,
}

impl Preview {
    /// The text or the look changed: build again after a pause.
    pub fn stale(&mut self) {
        self.due = Some(Instant::now() + DELAY);
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.due
    }

    /// True when the pause is over: repaint the preview.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self.due.is_some_and(|t| now >= t) {
            self.due = None;
            return true;
        }
        false
    }

    pub fn scrolling(&self) -> bool {
        self.scroll.running()
    }

    /// Builds the document from tab `id`'s `source` (revision `rev`) for a
    /// pane `r`, unless it was made for the same. While the typing goes on the
    /// last document stays.
    pub fn ensure(&mut self, id: &str, rev: u64, source: impl FnOnce() -> String, r: R, base: f32, m: &impl Metrics) {
        let maxw = (r.2 - 40.0).clamp(80.0, 760.0);
        let old = self.key.take();
        let same_tab = old.as_ref().is_some_and(|k| k.1 == id);
        let text_changed = !same_tab || old.as_ref().is_some_and(|k| k.0 != rev);
        let parse_now = !same_tab || (text_changed && self.due.is_none());
        let kept_rev = if parse_now { rev } else { old.as_ref().map_or(rev, |k| k.0) };
        if parse_now {
            self.doc = parse(&source());
        }
        if parse_now || old.as_ref().is_none_or(|k| k.2 != maxw || k.3 != base) {
            self.lay = richtext::layout(&self.doc, base, maxw, m);
        }
        self.scroll.layout(self.lay.height + 40.0, r.3);
        if !same_tab {
            self.scroll.reset();
        }
        self.key = Some((kept_rev, id.to_string(), maxw, base));
    }

    /// Drops the document (the tab is not Markdown, or the pane is hidden).
    pub fn clear(&mut self) {
        if self.key.is_some() {
            *self = Preview::default();
        }
    }

    pub fn colors() -> Colors {
        Colors::current()
    }
}
