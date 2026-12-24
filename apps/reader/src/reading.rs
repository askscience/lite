//! The open book as the window holds it: where the reader is (chapter and
//! offset, the page or the scroll), the chapters laid out around it, the
//! bookmarks, highlights and search hits, and the moves between pages.
//!
//! The place is an offset in the chapter's flat text (LiteAura's
//! `chapter:offset`); pages and scroll positions are worked out from it each
//! time a layout comes, so a new window size, a new font size or a new theme
//! keeps the same words on screen.

use std::rc::Rc;
use std::time::Instant;

use lite_reader_core::store::BookRow;
use lite_ui::richtext::{Layout, NO_OFF};
use lite_ui::R;
use serde_json::Value as Json;

use crate::typeset::{Hit, Info, LayKey, Laid};

/// Vertical room above and below the text on a page (LiteAura: 24 px).
pub const VPAD: f32 = 24.0;

/// Where the text goes (worked out on resize and when settings change).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Geo {
    /// The reading surface (the book's background).
    pub area: R,
    pub paged: bool,
    /// Columns side by side (a spread: 2).
    pub cols: usize,
    pub col_w: f32,
    pub gap: f32,
    /// The first column's left edge.
    pub x0: f32,
    /// Where a page's first line goes.
    pub top: f32,
    pub page_h: f32,
}

impl Geo {
    /// Column `k`'s left edge.
    pub fn col_x(&self, k: usize) -> f32 {
        self.x0 + k as f32 * (self.col_w + self.gap)
    }
}

/// A selection in the current chapter (flat offsets, `anchor` where the drag began).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sel {
    pub chapter: usize,
    pub anchor: u32,
    pub head: u32,
    pub dragging: bool,
}

impl Sel {
    pub fn range(&self) -> (u32, u32) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }
}

pub struct Open {
    pub row: BookRow,
    pub gen: u64,
    pub info: Option<Info>,
    pub error: Option<String>,
    /// Chapter lengths in flat characters (progress weighs them), when known.
    pub lengths: Vec<u32>,
    pub chapter: usize,
    pub offset: u32,
    /// Paged: the first page shown (a multiple of the columns).
    pub page: usize,
    /// Scroll: how far down the chapter the view is.
    pub scroll: f32,
    pub key: Option<LayKey>,
    pub laid: Vec<(usize, Rc<Laid>)>,
    pub asked: Vec<usize>,
    /// Show the chapter's end once it is laid out (paging back into it).
    pub to_end: bool,
    /// Show this element once the chapter is laid out (a link, a contents entry).
    pub anchor: Option<String>,
    pub bookmarks: Vec<Json>,
    pub highlights: Vec<Json>,
    pub hits: Vec<Hit>,
    pub searched: String,
    pub searching: bool,
    /// The search hit just jumped to: chapter, from, to.
    pub flash: Option<(usize, u32, u32)>,
    pub sel: Option<Sel>,
    /// The place last saved, and when the next save is due.
    pub saved: (usize, u32),
    pub save_due: Option<Instant>,
    pub started: Instant,
    /// The reflow note was closed.
    pub note_closed: bool,
    /// The first page was shown (timing).
    pub shown: bool,
}

impl Open {
    pub fn new(row: BookRow, gen: u64) -> Open {
        let (chapter, offset) = (row.pos_chapter.max(0) as usize, row.pos_offset.max(0) as u32);
        Open {
            row,
            gen,
            info: None,
            error: None,
            lengths: Vec::new(),
            chapter,
            offset,
            page: 0,
            scroll: 0.0,
            key: None,
            laid: Vec::new(),
            asked: Vec::new(),
            to_end: false,
            anchor: None,
            bookmarks: Vec::new(),
            highlights: Vec::new(),
            hits: Vec::new(),
            searched: String::new(),
            searching: false,
            flash: None,
            sel: None,
            saved: (chapter, offset),
            save_due: None,
            started: Instant::now(),
            note_closed: false,
            shown: false,
        }
    }

    pub fn chapters(&self) -> usize {
        self.info.as_ref().map_or(0, |i| i.chapters.len())
    }

    pub fn laid(&self, ch: usize) -> Option<&Rc<Laid>> {
        self.laid.iter().find(|(c, _)| *c == ch).map(|(_, l)| l)
    }

    pub fn cur(&self) -> Option<&Rc<Laid>> {
        self.laid(self.chapter)
    }

    /// The chapters to keep laid out: this one first, then the next, then the previous.
    pub fn wanted(&self) -> Vec<usize> {
        let n = self.chapters();
        let mut v = Vec::with_capacity(3);
        if self.chapter < n {
            v.push(self.chapter);
        }
        if self.chapter + 1 < n {
            v.push(self.chapter + 1);
        }
        if self.chapter > 0 && self.chapter - 1 < n {
            v.push(self.chapter - 1);
        }
        v
    }

    /// A chapter's title: its contents entry, its heading, or "Chapter n".
    pub fn chapter_title(&self, ch: usize) -> String {
        let Some(info) = &self.info else { return String::new() };
        if let Some(t) = info.toc.iter().find(|t| t.chapter == ch && !t.title.trim().is_empty()) {
            return t.title.trim().to_string();
        }
        match info.chapters.get(ch).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(s) => s.to_string(),
            None => lite_ui::i18n::tf("plugin.reader.chapterN", &[("n", &(ch + 1).to_string())]),
        }
    }

    /// The book's progress at the current place (LiteAura's `bookProgress`).
    pub fn progress(&self, g: &Geo) -> f64 {
        book_progress(&self.lengths, self.chapter, self.fraction(g))
    }

    /// The fraction of the current chapter read.
    pub fn fraction(&self, g: &Geo) -> f64 {
        if self.at_end(g) {
            return 1.0;
        }
        let len = self.cur().map(|l| l.chapter.len).or_else(|| self.lengths.get(self.chapter).copied()).unwrap_or(0);
        if len == 0 {
            return 0.0;
        }
        (self.offset as f64 / len as f64).clamp(0.0, 1.0)
    }

    /// Whether the end of the current chapter is on screen.
    pub fn chapter_end(&self, g: &Geo) -> bool {
        let Some(l) = self.cur() else { return false };
        if g.paged {
            self.page + g.cols.max(1) >= l.pages.len()
        } else {
            self.scroll + g.area.3 >= l.layout.height + 2.0 * VPAD - 1.0
        }
    }

    /// Whether the last page of the book is on screen.
    pub fn at_end(&self, g: &Geo) -> bool {
        let n = self.chapters();
        n > 0 && self.chapter + 1 >= n && self.chapter_end(g)
    }

    /// Puts the view on the place (after a layout came, or the geometry changed).
    pub fn settle(&mut self, g: &Geo) {
        let Some(l) = self.cur().cloned() else { return };
        if let Some(a) = self.anchor.take() {
            if let Some(off) = l.chapter.anchor(&a) {
                self.offset = off;
            }
        }
        if g.paged {
            let cols = g.cols.max(1);
            let pages = l.pages.len().max(1);
            if self.to_end {
                self.page = (pages - 1) / cols * cols;
                self.offset = l.page_offset(self.page);
            } else {
                self.page = l.page_of(self.offset.min(l.chapter.len)) / cols * cols;
            }
        } else {
            let max = (l.layout.height + 2.0 * VPAD - g.area.3).max(0.0);
            if self.to_end {
                self.scroll = max;
                self.offset = offset_at_y(&l.layout, self.scroll).unwrap_or(0);
            } else {
                let y = l.layout.line_of(self.offset).map_or(0.0, |i| l.layout.lines[i].y);
                self.scroll = y.clamp(0.0, max);
            }
        }
        self.to_end = false;
    }

    /// Goes to `chapter` at `offset`: the view follows once it is laid out.
    pub fn go(&mut self, g: &Geo, chapter: usize, offset: u32) {
        self.chapter = chapter.min(self.chapters().saturating_sub(1));
        self.offset = offset;
        self.to_end = false;
        self.sel = None;
        self.settle(g);
    }

    /// The next page (or the next chapter's first). False at the end.
    pub fn next(&mut self, g: &Geo) -> bool {
        let Some(l) = self.cur().cloned() else { return false };
        let cols = g.cols.max(1);
        self.sel = None;
        if self.page + cols < l.pages.len() {
            self.page += cols;
            self.offset = l.page_offset(self.page);
            return true;
        }
        if self.chapter + 1 < self.chapters() {
            self.chapter += 1;
            self.offset = 0;
            self.page = 0;
            self.scroll = 0.0;
            self.settle(g);
            return true;
        }
        false
    }

    /// The previous page (or the previous chapter's last). False at the start.
    pub fn prev(&mut self, g: &Geo) -> bool {
        let cols = g.cols.max(1);
        self.sel = None;
        if self.page >= cols && self.cur().is_some() {
            self.page -= cols;
            self.offset = self.cur().map_or(0, |l| l.page_offset(self.page));
            return true;
        }
        if self.chapter > 0 {
            self.chapter -= 1;
            self.offset = 0;
            self.to_end = true;
            self.settle(g);
            return true;
        }
        false
    }

    /// Scrolls by `dy` (scroll mode); past either end of the chapter it moves
    /// into the next or the previous one. True when the view moved.
    pub fn scroll_by(&mut self, g: &Geo, dy: f32) -> bool {
        let Some(l) = self.cur().cloned() else { return false };
        let max = (l.layout.height + 2.0 * VPAD - g.area.3).max(0.0);
        let to = self.scroll + dy;
        self.sel = None;
        if to > max + 1.0 && self.scroll >= max - 0.5 && dy > 0.0 {
            if self.chapter + 1 < self.chapters() {
                self.chapter += 1;
                self.offset = 0;
                self.scroll = 0.0;
                self.settle(g);
                return true;
            }
            return false;
        }
        if to < -1.0 && self.scroll <= 0.5 && dy < 0.0 {
            if self.chapter > 0 {
                self.chapter -= 1;
                self.offset = 0;
                self.to_end = true;
                self.settle(g);
                return true;
            }
            return false;
        }
        let to = to.clamp(0.0, max);
        if (to - self.scroll).abs() < 0.01 {
            return false;
        }
        self.scroll = to;
        self.offset = offset_at_y(&l.layout, to).unwrap_or(self.offset);
        true
    }

    /// The bookmark on the page shown, if any.
    pub fn bookmark_here(&self, g: &Geo) -> Option<String> {
        let l = self.cur()?;
        let (a, b) = self.shown_range(g, l);
        self.bookmarks
            .iter()
            .find(|bm| bm["chapter"].as_u64() == Some(self.chapter as u64) && (a..b.max(a + 1)).contains(&(bm["offset"].as_u64().unwrap_or(0) as u32)))
            .and_then(|bm| bm["bookmark_id"].as_str().map(str::to_string))
    }

    /// The offsets on screen, `[from, to)`.
    pub fn shown_range(&self, g: &Geo, l: &Laid) -> (u32, u32) {
        if g.paged {
            let a = l.page_offset(self.page);
            let end = self.page + g.cols.max(1);
            let b = if end >= l.pages.len() { l.chapter.len + 1 } else { l.page_offset(end) };
            (a, b)
        } else {
            let a = offset_at_y(&l.layout, self.scroll).unwrap_or(0);
            let b = offset_at_y(&l.layout, self.scroll + g.area.3).unwrap_or(l.chapter.len + 1);
            (a, b)
        }
    }

    /// The text shown from the place on (a bookmark's excerpt).
    pub fn excerpt(&self, n: usize) -> String {
        let Some(l) = self.cur() else { return String::new() };
        let t = text_between(&l.layout, self.offset, self.offset.saturating_add(n as u32 * 2));
        let t = t.trim();
        let mut s: String = t.chars().take(n).collect();
        if t.chars().count() > n {
            s.push('…');
        }
        s
    }

    /// The highlight covering `off` in the current chapter.
    pub fn highlight_at(&self, off: u32) -> Option<&Json> {
        self.highlights.iter().find(|h| h["chapter"].as_u64() == Some(self.chapter as u64) && (h["start"].as_u64().unwrap_or(0) as u32..h["end"].as_u64().unwrap_or(0) as u32).contains(&off))
    }
}

/// The first source offset at or after `y` in a layout.
pub fn offset_at_y(lay: &Layout, y: f32) -> Option<u32> {
    let i = lay.first_at(y);
    lay.lines[i.min(lay.lines.len())..].iter().find_map(|l| l.span().map(|s| s.0))
}

/// A passage to read aloud from `a`, before `b`: whole sentences, at least `room`
/// characters when there are that many. With it, where the next one begins.
pub fn passage(lay: &Layout, a: u32, b: u32, room: usize) -> (String, u32) {
    let mut out = String::new();
    let mut last: Option<(u32, char)> = None;
    let mut count = 0;
    let first = lay.line_of(a).unwrap_or(0);
    for line in &lay.lines[first.min(lay.lines.len())..] {
        for f in line.frags.iter().filter(|f| f.off != NO_OFF) {
            if f.off >= b {
                return (out, b);
            }
            for (k, c) in f.text.chars().enumerate() {
                let o = f.off + k as u32;
                if o < a || o >= b {
                    continue;
                }
                let gap = last.is_some_and(|(p, _)| o > p + 1) || c.is_whitespace();
                if gap && count >= room && last.is_some_and(|(_, l)| matches!(l, '.' | '!' | '?' | '…' | '"' | '”' | '»' | '。')) {
                    return (out, o);
                }
                if gap && !out.ends_with(' ') {
                    out.push(' ');
                }
                if !c.is_whitespace() {
                    out.push(c);
                    count += 1;
                    last = Some((o, c));
                }
            }
        }
    }
    (out, b)
}

/// The text of `[a, b)` as the layout holds it (collapsed spaces and line
/// ends as single spaces).
pub fn text_between(lay: &Layout, a: u32, b: u32) -> String {
    let mut out = String::new();
    let mut last: Option<u32> = None;
    let first = lay.line_of(a).unwrap_or(0);
    for line in &lay.lines[first.min(lay.lines.len())..] {
        for f in line.frags.iter().filter(|f| f.off != NO_OFF) {
            if f.off >= b {
                return out;
            }
            for (k, c) in f.text.chars().enumerate() {
                let o = f.off + k as u32;
                if o < a || o >= b {
                    continue;
                }
                if let Some(p) = last {
                    if o > p + 1 && !out.ends_with(' ') {
                        out.push(' ');
                    }
                }
                out.push(c);
                last = Some(o);
            }
        }
    }
    out
}

/// LiteAura's `bookProgress`: the fraction of the book, chapters weighed by length.
pub fn book_progress(lengths: &[u32], chapter: usize, fraction: f64) -> f64 {
    if lengths.is_empty() {
        return 0.0;
    }
    let w: Vec<f64> = lengths.iter().map(|l| (*l).max(1) as f64).collect();
    let total: f64 = w.iter().sum();
    let before: f64 = w.iter().take(chapter).sum();
    let here = w.get(chapter).copied().unwrap_or(0.0) * fraction.clamp(0.0, 1.0);
    ((before + here) / total).clamp(0.0, 1.0)
}

/// LiteAura's `locateProgress`: the chapter and the fraction of it for a fraction of the book.
pub fn locate_progress(lengths: &[u32], progress: f64) -> (usize, f64) {
    if lengths.is_empty() {
        return (0, 0.0);
    }
    let w: Vec<f64> = lengths.iter().map(|l| (*l).max(1) as f64).collect();
    let total: f64 = w.iter().sum();
    let mut target = progress.clamp(0.0, 1.0) * total;
    for (i, wi) in w.iter().enumerate() {
        if target < *wi || i == w.len() - 1 {
            return (i, (target / wi).min(1.0));
        }
        target -= wi;
    }
    (w.len() - 1, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_ui::richtext::{self, Block, Doc, Para, Run, Style};
    use lite_ui::Text;

    #[test]
    fn progress_matches_liteaura() {
        let l = [100, 300, 100];
        assert!((book_progress(&l, 1, 0.5) - 0.5).abs() < 1e-9);
        assert_eq!(book_progress(&[], 0, 0.5), 0.0);
        let (c, f) = locate_progress(&l, 0.5);
        assert_eq!(c, 1);
        assert!((f - 0.5).abs() < 1e-9);
        assert_eq!(locate_progress(&l, 1.0), (2, 1.0));
    }

    #[test]
    fn text_between_joins_runs_with_single_spaces() {
        let mut d = Doc::default();
        let p = Para { runs: vec![Run::new("Hello", Style::default(), 0), Run::new("world again", Style::default(), 7)], ..Para::default() };
        d.push(Block::Text(p));
        let text = Text::new();
        let lay = richtext::layout_with(&d, &richtext::Opts::new(16.0, 400.0), &text);
        assert_eq!(text_between(&lay, 0, 12), "Hello world");
        assert_eq!(text_between(&lay, 2, 5), "llo");
        assert_eq!(offset_at_y(&lay, 0.0), Some(0));
    }
}
