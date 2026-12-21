//! Find in the document: matches gathered page by page as the text layers
//! come from the render pool (the current page first, then on, wrapping),
//! kept as rectangles only, so a 300-page search never holds the glyphs of
//! every page.

use pdfcraft_render::PageText;

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub page: usize,
    /// One rectangle per line, page view points [x0, y0, x1, y1].
    pub rects: Vec<[f32; 4]>,
}

#[derive(Debug, Default)]
pub struct Search {
    pub query: String,
    pub hits: Vec<Match>,
    /// Pages still to read, in the order they are read.
    todo: Vec<usize>,
    pub current: Option<usize>,
    pages: usize,
}

/// Text layers asked for at a time, behind the pictures.
pub const BATCH: usize = 4;

impl Search {
    /// A new search for `query` over `pages` pages, starting at `from`.
    pub fn start(&mut self, query: &str, pages: usize, from: usize) {
        self.query = query.trim().to_string();
        self.hits.clear();
        self.current = None;
        self.pages = pages;
        self.todo = if self.query.is_empty() || pages == 0 { Vec::new() } else { (0..pages).map(|i| (from + i) % pages).collect() };
    }

    pub fn clear(&mut self) {
        self.start("", 0, 0);
    }

    pub fn active(&self) -> bool {
        !self.query.is_empty()
    }

    /// Still reading pages.
    pub fn running(&self) -> bool {
        !self.todo.is_empty()
    }

    /// The next pages whose text is wanted.
    pub fn wanted(&self) -> &[usize] {
        &self.todo[..self.todo.len().min(BATCH)]
    }

    /// A page's text came: its matches join the list (in page order). True
    /// when it was one the search waited for.
    pub fn add(&mut self, page: usize, text: &PageText) -> bool {
        let Some(i) = self.todo.iter().position(|&p| p == page) else { return false };
        self.todo.remove(i);
        let found: Vec<Match> = text.find(&self.query).into_iter().map(|r| Match { page, rects: text.line_rects(r) }).collect();
        let at = self.hits.partition_point(|m| m.page < page);
        let n = found.len();
        self.hits.splice(at..at, found);
        // Keep the current match on the same hit.
        if let Some(c) = self.current.as_mut() {
            if *c >= at {
                *c += n;
            }
        } else if n > 0 {
            self.current = Some(at);
        }
        true
    }

    /// A page with no text layer (it failed): skip it.
    pub fn skip(&mut self, page: usize) {
        self.todo.retain(|&p| p != page);
    }

    /// Steps to the next (or previous) match: its index.
    pub fn step(&mut self, back: bool) -> Option<usize> {
        let n = self.hits.len();
        if n == 0 {
            return None;
        }
        let c = match self.current {
            None => 0,
            Some(c) if back => (c + n - 1) % n,
            Some(c) => (c + 1) % n,
        };
        self.current = Some(c);
        Some(c)
    }

    /// The first match at or after `page` becomes current.
    pub fn go_near(&mut self, page: usize) {
        if !self.hits.is_empty() {
            let i = self.hits.partition_point(|m| m.page < page);
            self.current = Some(i % self.hits.len());
        }
    }

    pub fn current_match(&self) -> Option<&Match> {
        self.hits.get(self.current?)
    }

    pub fn on_page(&self, page: usize) -> impl Iterator<Item = (usize, &Match)> {
        let a = self.hits.partition_point(|m| m.page < page);
        let b = self.hits.partition_point(|m| m.page <= page);
        self.hits[a..b].iter().enumerate().map(move |(i, m)| (a + i, m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdfcraft_render::TextGlyph;

    fn page(text: &str) -> PageText {
        let mut t = PageText::default();
        for (i, c) in text.chars().enumerate() {
            let x = i as f32 * 6.0;
            t.glyphs.push(TextGlyph { text: c.to_string(), rect: [x, 10.0, x + 6.0, 20.0], quad: [[x, 20.0], [x + 6.0, 20.0], [x + 6.0, 10.0], [x, 10.0]], direction: [1.0, 0.0] });
            t.line_of.push(0);
            t.space_before.push(false);
        }
        t
    }

    #[test]
    fn gathers_matches_in_page_order() {
        let mut s = Search::default();
        s.start("cat", 3, 1);
        assert_eq!(s.wanted(), &[1, 2, 0]);
        assert!(s.add(1, &page("a cat and a CAT")));
        assert_eq!(s.hits.len(), 2);
        assert_eq!(s.current, Some(0));
        assert!(s.add(0, &page("cat")));
        // The match on page 0 comes first; the current one is still page 1's.
        assert_eq!(s.hits[0].page, 0);
        assert_eq!(s.current, Some(1));
        assert!(!s.add(0, &page("cat")));
        s.skip(2);
        assert!(!s.running());
        assert_eq!(s.step(false), Some(2));
        assert_eq!(s.step(false), Some(0));
        assert_eq!(s.step(true), Some(2));
        assert_eq!(s.on_page(1).count(), 2);
        assert_eq!(s.hits[1].rects.len(), 1);
    }
}
