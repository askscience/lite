//! Rows on screen and lines in the scrollback.
//!
//! The screen is a `Vec<Row>`, each exactly as wide as the terminal. A row
//! that scrolls off the top becomes a [`Line`] in the history: its text as a
//! string and its styles as runs, with the trailing blanks cut. A line of 40
//! plain characters takes about 100 bytes there instead of 16 per cell, so
//! thousands of lines of scrollback fit the netbook's memory.

use super::cell::{flags, width, Cell, Style};

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// The text goes on in the next row (an automatic wrap, not a newline).
    pub wrapped: bool,
}

impl Row {
    pub fn new(cols: usize, style: Style) -> Row {
        Row { cells: vec![Cell::blank(style); cols], wrapped: false }
    }

    /// Clears the row to blanks of `style`, keeping its width and allocation.
    pub fn clear(&mut self, style: Style) {
        self.cells.fill(Cell::blank(style));
        self.wrapped = false;
    }

    /// The columns before the trailing empty cells.
    pub fn used(&self) -> usize {
        self.cells.iter().rposition(|c| !c.is_empty()).map_or(0, |i| i + 1)
    }

    /// Sets the width, filling new cells with blanks. A wide character cut in
    /// half at the new edge is cleared.
    pub fn resize(&mut self, cols: usize) {
        self.cells.resize(cols, Cell::BLANK);
        if let Some(last) = self.cells.last_mut() {
            if last.is_wide() {
                *last = Cell::BLANK;
            }
        }
    }

    /// The row's text, trailing blanks cut, wide characters once.
    pub fn text(&self) -> String {
        let mut s = String::with_capacity(self.cells.len());
        for c in &self.cells[..self.used()] {
            if !c.is_spacer() {
                s.push(c.ch);
            }
        }
        s
    }
}

/// A row in the scrollback.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// The characters, one per cell (a wide character once, for two cells).
    pub text: Box<str>,
    /// The style from each column on: `(column, style)`, the first at 0.
    runs: Box<[(u16, Style)]>,
    pub wrapped: bool,
}

impl Line {
    /// The compact form of `row`.
    pub fn from_row(row: &Row) -> Line {
        let used = row.used();
        let mut text = String::with_capacity(used);
        let mut runs: Vec<(u16, Style)> = Vec::new();
        for (col, c) in row.cells[..used].iter().enumerate() {
            if c.is_spacer() {
                continue;
            }
            if runs.last().is_none_or(|(_, s)| *s != c.style) {
                runs.push((col as u16, c.style));
            }
            text.push(c.ch);
        }
        Line { text: text.into_boxed_str(), runs: runs.into_boxed_slice(), wrapped: row.wrapped }
    }

    /// Back to cells, `cols` wide (cut or padded with blanks).
    pub fn to_row(&self, cols: usize) -> Row {
        let mut cells = Vec::with_capacity(cols);
        self.cells_into(&mut cells);
        cells.resize(cols, Cell::BLANK);
        if cols > 0 && cells[cols - 1].is_wide() {
            cells[cols - 1] = Cell::BLANK;
        }
        Row { cells, wrapped: self.wrapped }
    }

    /// Appends the line's cells (without padding) to `out`.
    pub fn cells_into(&self, out: &mut Vec<Cell>) {
        let mut run = 0;
        let mut col = 0usize;
        let mut style = self.runs.first().map(|r| r.1).unwrap_or_default();
        for ch in self.text.chars() {
            while run < self.runs.len() && self.runs[run].0 as usize <= col {
                style = self.runs[run].1;
                run += 1;
            }
            out.push(Cell { ch, style });
            col += 1;
            if style.flags & flags::WIDE != 0 {
                out.push(Cell { ch: ' ', style: Style { flags: (style.flags & !flags::WIDE) | flags::SPACER, ..style } });
                col += 1;
            }
        }
    }

    /// The columns the line takes.
    pub fn cols(&self) -> usize {
        let wide = self.runs.iter().any(|r| r.1.flags & flags::WIDE != 0);
        if !wide {
            return self.text.chars().count();
        }
        let mut v = Vec::new();
        self.cells_into(&mut v);
        v.len()
    }

    /// Heap bytes the line holds.
    pub fn heap_bytes(&self) -> usize {
        self.text.len() + self.runs.len() * std::mem::size_of::<(u16, Style)>()
    }
}

/// Lays the logical lines of `rows` (rows joined where they wrapped) out again
/// for `cols` columns. Returns the new rows and where `cursor` (row, column in
/// `rows`) went. Trailing blanks of each logical line are dropped, so text
/// that fits joins back into one row.
pub fn reflow(rows: Vec<Row>, cols: usize, cursor: (usize, usize)) -> (Vec<Row>, (usize, usize)) {
    reflow_map(rows, cols, cursor, &mut Vec::new())
}

/// [`reflow`], also filling `map` with the new row each old row's text
/// starts in (for marks).
pub fn reflow_map(rows: Vec<Row>, cols: usize, cursor: (usize, usize), map: &mut Vec<usize>) -> (Vec<Row>, (usize, usize)) {
    let cols = cols.max(1);
    map.clear();
    // The old rows of the logical line being joined, with their offsets in it.
    let mut pending: Vec<usize> = Vec::new();
    let mut out: Vec<Row> = Vec::with_capacity(rows.len());
    let mut new_cursor = (0, 0);
    let mut logical: Vec<Cell> = Vec::new();
    // Offset of the cursor in the current logical line, when it is in it.
    let mut cursor_at: Option<usize> = None;
    let mut iter = rows.into_iter().enumerate().peekable();
    while let Some((i, row)) = iter.next() {
        let start = logical.len();
        pending.push(start);
        if i == cursor.0 {
            cursor_at = Some(start + cursor.1);
        }
        if row.wrapped {
            logical.extend_from_slice(&row.cells);
            if iter.peek().is_some() {
                continue;
            }
        } else {
            // The cursor's row keeps the blanks up to the cursor (a prompt's space).
            let n = if i == cursor.0 { row.used().max(cursor.1.min(row.cells.len())) } else { row.used() };
            logical.extend_from_slice(&row.cells[..n]);
        }
        // A whole logical line: split it for the new width.
        let len = logical.len();
        let keep = logical.iter().rposition(|c| !c.is_empty()).map_or(0, |p| p + 1);
        let keep = cursor_at.map_or(keep, |c| keep.max(c.min(len)));
        logical.truncate(keep);
        let first = out.len();
        let mut pos = 0;
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        loop {
            let mut end = (pos + cols).min(logical.len());
            // Never split a wide character from its right half.
            if end < logical.len() && end > pos && logical[end - 1].is_wide() {
                end -= 1;
            }
            let mut cells: Vec<Cell> = logical[pos..end].to_vec();
            let more = end < logical.len();
            cells.resize(cols, Cell::BLANK);
            out.push(Row { cells, wrapped: more });
            ranges.push((pos, end));
            if !more {
                break;
            }
            pos = end;
        }
        for off in pending.drain(..) {
            let k = ranges.iter().position(|&(a, b)| off >= a && off < b).unwrap_or(ranges.len() - 1);
            map.push(first + k);
        }
        if let Some(c) = cursor_at.take() {
            // The new row of this line that holds offset c (past the end: the last).
            let k = ranges.iter().position(|&(a, b)| c >= a && c < b).unwrap_or(ranges.len() - 1);
            let (a, _) = ranges[k];
            new_cursor = (first + k, (c.saturating_sub(a)).min(cols - 1));
        }
        logical.clear();
    }
    (out, new_cursor)
}

/// The width of `s` in columns.
pub fn str_width(s: &str) -> usize {
    s.chars().map(width).sum()
}

#[cfg(test)]
mod tests {
    use super::super::cell::Color;
    use super::*;

    fn row(s: &str, cols: usize, wrapped: bool) -> Row {
        let mut r = Row::new(cols, Style::default());
        let mut col = 0;
        for ch in s.chars() {
            let w = width(ch);
            let mut st = Style::default();
            if w == 2 {
                st.flags |= flags::WIDE;
            }
            r.cells[col] = Cell { ch, style: st };
            if w == 2 {
                r.cells[col + 1] = Cell { ch: ' ', style: Style { flags: flags::SPACER, ..Style::default() } };
            }
            col += w;
        }
        r.wrapped = wrapped;
        r
    }

    #[test]
    fn lines_round_trip() {
        let mut r = row("hello 中文 x", 20, true);
        r.cells[1].style.fg = Color::indexed(1);
        r.cells[2].style.bg = Color::rgb(1, 2, 3);
        let l = Line::from_row(&r);
        assert_eq!(&*l.text, "hello 中文 x");
        assert!(l.wrapped);
        assert_eq!(l.to_row(20), r);
        assert_eq!(l.cols(), 12);
    }

    #[test]
    fn lines_drop_trailing_blanks() {
        let r = row("ab", 80, false);
        let l = Line::from_row(&r);
        assert_eq!(&*l.text, "ab");
        assert!(l.heap_bytes() < 40);
    }

    #[test]
    fn reflow_joins_and_splits() {
        let rows = vec![row("abcde", 5, true), row("fgh", 5, false), row("xy", 5, false)];
        let (out, cur) = reflow(rows, 10, (2, 2));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].text(), "abcdefgh");
        assert!(!out[0].wrapped);
        assert_eq!(out[1].text(), "xy");
        assert_eq!(cur, (1, 2));

        let rows = vec![row("abcdefgh", 10, false)];
        let (out, cur) = reflow(rows, 3, (0, 8));
        let texts: Vec<String> = out.iter().map(|r| r.text()).collect();
        assert_eq!(texts, ["abc", "def", "gh"]);
        assert!(out[0].wrapped && out[1].wrapped && !out[2].wrapped);
        assert_eq!(cur, (2, 2));
    }

    #[test]
    fn reflow_keeps_wide_characters_whole() {
        let rows = vec![row("ab中", 4, false)];
        let (out, _) = reflow(rows, 3, (0, 0));
        assert_eq!(out[0].text(), "ab");
        assert!(out[0].wrapped);
        assert_eq!(out[1].text(), "中");
        assert!(out[1].cells[1].is_spacer());
    }
}
