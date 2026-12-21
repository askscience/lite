//! Cells, styles and colours: the terminal's grid is made of [`Cell`]s, 16
//! bytes each (a character and its [`Style`]).

/// A cell colour: the default (the palette's foreground or background), one of
/// the 256 indexed colours, or a 24-bit colour. Packed in one `u32`: the top
/// byte says which.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Color(u32);

/// What a [`Color`] holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorKind {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl Color {
    pub const DEFAULT: Color = Color(0);

    pub const fn indexed(i: u8) -> Color {
        Color(0x0100_0000 | i as u32)
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color(0x0200_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32)
    }

    pub fn kind(self) -> ColorKind {
        match self.0 >> 24 {
            1 => ColorKind::Indexed(self.0 as u8),
            2 => ColorKind::Rgb((self.0 >> 16) as u8, (self.0 >> 8) as u8, self.0 as u8),
            _ => ColorKind::Default,
        }
    }

    pub fn is_default(self) -> bool {
        self.0 == 0
    }
}

/// Cell attributes, as bits of [`Style::flags`].
pub mod flags {
    pub const BOLD: u16 = 1;
    pub const DIM: u16 = 1 << 1;
    pub const ITALIC: u16 = 1 << 2;
    pub const UNDERLINE: u16 = 1 << 3;
    pub const BLINK: u16 = 1 << 4;
    pub const INVERSE: u16 = 1 << 5;
    pub const HIDDEN: u16 = 1 << 6;
    pub const STRIKE: u16 = 1 << 7;
    /// The left half of a double-width character.
    pub const WIDE: u16 = 1 << 8;
    /// The right half of a double-width character: drawn by the cell before it.
    pub const SPACER: u16 = 1 << 9;
    pub const DOUBLE_UNDERLINE: u16 = 1 << 10;
    pub const CURLY_UNDERLINE: u16 = 1 << 11;
    pub const OVERLINE: u16 = 1 << 12;
    /// Every underline kind.
    pub const ANY_UNDERLINE: u16 = UNDERLINE | DOUBLE_UNDERLINE | CURLY_UNDERLINE;
}

/// How a cell is drawn. `link` is an OSC 8 hyperlink (an index into the
/// terminal's link table, 0 for none).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub flags: u16,
    pub link: u16,
}

impl Style {
    /// The style an erase leaves: only the background colour is kept
    /// (xterm's background colour erase).
    pub fn erased(self) -> Style {
        Style { bg: self.bg, ..Style::default() }
    }

    pub fn has(self, f: u16) -> bool {
        self.flags & f != 0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub ch: char,
    pub style: Style,
}

impl Default for Cell {
    fn default() -> Self {
        Cell::BLANK
    }
}

impl Cell {
    pub const BLANK: Cell = Cell { ch: ' ', style: Style { fg: Color::DEFAULT, bg: Color::DEFAULT, flags: 0, link: 0 } };

    pub fn blank(style: Style) -> Cell {
        Cell { ch: ' ', style: style.erased() }
    }

    /// A space with no colour, attribute or link.
    pub fn is_empty(&self) -> bool {
        *self == Cell::BLANK
    }

    pub fn is_spacer(&self) -> bool {
        self.style.flags & flags::SPACER != 0
    }

    pub fn is_wide(&self) -> bool {
        self.style.flags & flags::WIDE != 0
    }
}

/// Columns a character takes: 0 (combining marks and other zero-width
/// characters), 1, or 2 (East Asian wide characters and most emoji).
#[inline]
pub fn width(c: char) -> usize {
    if (c as u32) < 0x300 {
        // ASCII and Latin: one column (controls never reach the grid).
        return 1;
    }
    unicode_width::UnicodeWidthChar::width(c).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_stay_small() {
        assert_eq!(std::mem::size_of::<Cell>(), 16);
        assert_eq!(std::mem::size_of::<Style>(), 12);
    }

    #[test]
    fn colors_pack_and_unpack() {
        assert_eq!(Color::DEFAULT.kind(), ColorKind::Default);
        assert_eq!(Color::indexed(196).kind(), ColorKind::Indexed(196));
        assert_eq!(Color::rgb(1, 2, 3).kind(), ColorKind::Rgb(1, 2, 3));
        assert_ne!(Color::indexed(0), Color::DEFAULT);
    }

    #[test]
    fn widths() {
        assert_eq!(width('a'), 1);
        assert_eq!(width('é'), 1);
        assert_eq!(width('中'), 2);
        assert_eq!(width('\u{301}'), 0);
        assert_eq!(width('─'), 1);
    }
}
