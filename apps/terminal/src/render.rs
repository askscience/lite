//! Drawing a terminal: cell backgrounds in runs, one glyph per cell from
//! lite-ui's glyph cache (DejaVu Sans Mono), underlines, the cursor, the
//! selection and search matches, the shell integration's marks, and the line
//! drawing and block characters drawn as shapes so borders join between
//! cells. Only the rows inside the damaged area are touched.

use lite_terminal_core::palette::{self, Rgb};
use lite_terminal_core::term::select::{Match, Point, Selection};
use lite_terminal_core::term::{flags, Cell, ColorKind, CursorShape, MarkKind, Style, Term};
use lite_ui::canvas::fill_rect;
use lite_ui::color::{fade, mix};
use lite_ui::emoji;
use lite_ui::text::Weight;
use lite_ui::theme::{self, Entry};
use lite_ui::tiny_skia::Color;
use lite_ui::{Canvas, Text, R};

/// The theme's terminal palette (the `theme` palette): LiteAura's
/// `--terminal-*` tokens as theme keys.
pub static THEME: &[Entry] = &[
    Entry::color("terminal.background", "@background"),
    Entry::color("terminal.foreground", "@text"),
    Entry::color("terminal.cursor", "@accent"),
    Entry::color("terminal.selection", "@accent/35%"),
    Entry::color("terminal.black", "#000000"),
    Entry::color("terminal.red", "#cd3131"),
    Entry::color("terminal.green", "#0dbc79"),
    Entry::color("terminal.yellow", "#e5e510"),
    Entry::color("terminal.blue", "#2472c8"),
    Entry::color("terminal.magenta", "#bc3fbc"),
    Entry::color("terminal.cyan", "#11a8cd"),
    Entry::color("terminal.white", "#e5e5e5"),
    Entry::color("terminal.bright_black", "#666666"),
    Entry::color("terminal.bright_red", "#f14c4c"),
    Entry::color("terminal.bright_green", "#23d18b"),
    Entry::color("terminal.bright_yellow", "#f5f543"),
    Entry::color("terminal.bright_blue", "#3b8eea"),
    Entry::color("terminal.bright_magenta", "#d670d6"),
    Entry::color("terminal.bright_cyan", "#29b8db"),
    Entry::color("terminal.bright_white", "#ffffff"),
];

const ANSI_KEYS: [&str; 16] = [
    "terminal.black",
    "terminal.red",
    "terminal.green",
    "terminal.yellow",
    "terminal.blue",
    "terminal.magenta",
    "terminal.cyan",
    "terminal.white",
    "terminal.bright_black",
    "terminal.bright_red",
    "terminal.bright_green",
    "terminal.bright_yellow",
    "terminal.bright_blue",
    "terminal.bright_magenta",
    "terminal.bright_cyan",
    "terminal.bright_white",
];

fn rgb(c: Rgb) -> Color {
    Color::from_rgba8(c.0, c.1, c.2, 255)
}

fn to_rgb(c: Color) -> Rgb {
    let u = c.to_color_u8();
    (u.red(), u.green(), u.blue())
}

/// The colours a terminal is drawn with.
#[derive(Clone)]
pub struct Colors {
    pub bg: Color,
    pub fg: Color,
    pub cursor: Color,
    pub selection: Color,
    pub table: [Color; 256],
    /// The theme's accent, for the active search match and marks.
    pub accent: Color,
    pub danger: Color,
    pub ok: Color,
    pub muted: Color,
}

impl Colors {
    /// For palette `name` (`theme` reads the theme's keys).
    pub fn new(name: &str) -> Colors {
        let th = theme::current();
        let (bg, fg, cursor, selection, ansi) = match palette::named(name) {
            Some(p) => (rgb(p.background), rgb(p.foreground), rgb(p.cursor), fade(rgb(p.selection.0), p.selection.1), p.ansi.map(rgb)),
            None => {
                let bg = th.color("terminal.background");
                let mut ansi = ANSI_KEYS.map(|k| th.color(k));
                // A light theme that leaves the ANSI keys alone gets the light set.
                let defaults = ANSI_KEYS.iter().zip(palette::DARK_ANSI).all(|(k, d)| to_rgb(th.color(k)) == d);
                if defaults && palette::luminance(to_rgb(bg)) > 0.5 {
                    ansi = palette::LIGHT_ANSI.map(rgb);
                }
                (bg, th.color("terminal.foreground"), th.color("terminal.cursor"), th.color("terminal.selection"), ansi)
            }
        };
        let mut table = [Color::BLACK; 256];
        for (i, c) in table.iter_mut().enumerate() {
            *c = if i < 16 { ansi[i] } else { rgb(palette::xterm(i as u8)) };
        }
        let mut bg = bg;
        bg.set_alpha(1.0);
        Colors { bg, fg, cursor, selection, table, accent: th.color("palette.accent"), danger: th.color("palette.danger"), ok: rgb((0x23, 0xd1, 0x8b)), muted: th.color("palette.muted") }
    }

    pub fn rgb_bg(&self) -> Rgb {
        to_rgb(self.bg)
    }

    pub fn rgb_fg(&self) -> Rgb {
        to_rgb(self.fg)
    }

    pub fn rgb_cursor(&self) -> Rgb {
        to_rgb(self.cursor)
    }

    fn color(&self, c: lite_terminal_core::term::Color, default: Color, term: &Term) -> Color {
        match c.kind() {
            ColorKind::Default => default,
            ColorKind::Indexed(i) => match term.palette_override(i) {
                Some(o) => rgb(o),
                None => self.table[i as usize],
            },
            ColorKind::Rgb(r, g, b) => Color::from_rgba8(r, g, b, 255),
        }
    }

    /// A cell's foreground and background, with bold-as-bright, dim, inverse
    /// and hidden applied.
    pub fn cell(&self, st: &Style, term: &Term) -> (Color, Color) {
        let (dfg, dbg) = if term.modes.reverse { (self.bg, self.fg) } else { (self.fg, self.bg) };
        let mut fg_c = st.fg;
        if st.has(flags::BOLD) {
            if let ColorKind::Indexed(i @ 0..=7) = st.fg.kind() {
                fg_c = lite_terminal_core::term::Color::indexed(i + 8);
            }
        }
        let mut fg = self.color(fg_c, dfg, term);
        let mut bg = self.color(st.bg, dbg, term);
        if st.has(flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if st.has(flags::DIM) {
            fg = mix(bg, fg, 0.6);
        }
        if st.has(flags::HIDDEN) {
            fg = bg;
        }
        (fg, bg)
    }
}

/// Cell size and the font, for a font size in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cells {
    /// The size handed to lite-ui's text (it applies the theme's text scale).
    pub size: f32,
    pub w: f32,
    pub h: f32,
    /// From the top of a cell to the baseline.
    pub base: f32,
}

impl Cells {
    pub fn new(text: &Text, size: f32) -> Cells {
        let px = theme::text_size(size);
        let w = text.advance('0', size, Weight::Mono).round().max(1.0);
        let h = (px * 1.25).round().max(2.0);
        // DejaVu Sans Mono: ascent 0.928 em, descent 0.236 em.
        // Text at another size than asked grows from its middle (`Text::draw`).
        let base = ((h - px * 1.164) / 2.0 + px * 0.928 - (px - size) * 0.36).round();
        Cells { size, w, h, base }
    }

    /// Columns and rows that fit in `w`×`h` pixels.
    pub fn fit(&self, w: f32, h: f32) -> (usize, usize) {
        (((w / self.w).floor() as usize).max(2), ((h / self.h).floor() as usize).max(1))
    }
}

/// What to draw over the text.
pub struct Overlay<'a> {
    pub selection: Option<(Point, Point)>,
    pub matches: &'a [Match],
    pub current: Option<usize>,
    /// The link under the pointer: underlined.
    pub link: Option<(Point, Point)>,
    pub focused: bool,
    /// The window has the keyboard.
    pub active: bool,
}

/// The left gutter where the shell integration's marks show.
pub const GUTTER: f32 = 14.0;

/// Paints `term` in `r` (the pane), only the rows the canvas needs.
#[allow(clippy::too_many_arguments)]
pub fn paint(cv: &mut Canvas, text: &mut Text, term: &Term, r: R, cells: &Cells, colors: &Colors, ov: &Overlay, scratch: &mut Vec<Cell>) {
    let (x0, y0) = (r.0 + GUTTER, r.1);
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    fill_rect(cv, r.0, r.1, r.2, r.3, colors.bg);
    let rows = term.rows();
    let cols = term.cols();
    let mut glyph = [0u8; 4];
    for i in 0..rows {
        let ry = y0 + i as f32 * cells.h;
        if !cv.visible(r.0, ry, r.2, cells.h) {
            continue;
        }
        let line = term.view_line(i);
        let row = term.view_row(i, scratch);
        // Backgrounds, in runs of one colour.
        let mut col = 0;
        while col < cols.min(row.len()) {
            let (_, bg) = colors.cell(&row[col].style, term);
            let start = col;
            col += 1;
            while col < cols.min(row.len()) && colors.cell(&row[col].style, term).1 == bg {
                col += 1;
            }
            if bg != colors.bg {
                fill_rect(cv, x0 + start as f32 * cells.w, ry, (col - start) as f32 * cells.w, cells.h, bg);
            }
        }
        // Matches and the selection, under the text.
        for (k, m) in ov.matches.iter().enumerate() {
            if line < m.start.line || line > m.end.line {
                continue;
            }
            let a = if line == m.start.line { m.start.col } else { 0 };
            let b = if line == m.end.line { m.end.col + 1 } else { cols };
            let c = if ov.current == Some(k) { fade(colors.accent, 0.75) } else { fade(colors.accent, 0.3) };
            fill_rect(cv, x0 + a as f32 * cells.w, ry, (b.saturating_sub(a)) as f32 * cells.w, cells.h, c);
        }
        if let Some((a, b)) = ov.selection {
            if line >= a.line && line <= b.line {
                let ca = if line == a.line { a.col } else { 0 };
                let cb = if line == b.line { (b.col + 1).min(cols) } else { cols };
                if cb > ca {
                    fill_rect(cv, x0 + ca as f32 * cells.w, ry, (cb - ca) as f32 * cells.w, cells.h, colors.selection);
                }
            }
        }
        // Text.
        let base = ry + cells.base;
        // Cells already drawn by the picture before them.
        let mut taken = 0;
        for (c, cell) in row.iter().enumerate().take(cols) {
            if cell.is_spacer() {
                continue;
            }
            let st = cell.style;
            let cx = x0 + c as f32 * cells.w;
            let (fg, _) = colors.cell(&st, term);
            if cell.ch != ' ' && c >= taken && !st.has(flags::HIDDEN) {
                let cw = if cell.is_wide() { cells.w * 2.0 } else { cells.w };
                if !draw_shape(cv, cell.ch, cx, ry, cw, cells.h, fg) {
                    let weight = if st.has(flags::BOLD) { Weight::MonoBold } else { Weight::Mono };
                    // Two letters make a flag, a hand and a skin tone one hand.
                    let after = c + if cell.is_wide() { 2 } else { 1 };
                    let mate = row.get(after).map(|n| n.ch).filter(|n| (emoji::flag_letter(cell.ch) && emoji::flag_letter(*n)) || (cell.is_wide() && emoji::skin_tone(*n)));
                    if let Some(m) = mate {
                        taken = after + 1;
                        text.draw(cv, &String::from_iter([cell.ch, m]), cx, base, cells.size, weight, fg);
                    } else {
                        text.draw(cv, cell.ch.encode_utf8(&mut glyph), cx, base, cells.size, weight, fg);
                    }
                }
            }
            let underline = st.flags & flags::ANY_UNDERLINE != 0 || (st.link != 0 && ov.link.is_some_and(|(a, b)| Selection::contains((a, b), line, c)));
            let w = if cell.is_wide() { cells.w * 2.0 } else { cells.w };
            if underline || ov.link.is_some_and(|(a, b)| Selection::contains((a, b), line, c)) {
                let uy = (base + 2.0).min(ry + cells.h - 1.0);
                fill_rect(cv, cx, uy, w, 1.0, fg);
                if st.has(flags::DOUBLE_UNDERLINE) {
                    fill_rect(cv, cx, (uy - 2.0).max(ry), w, 1.0, fg);
                }
            }
            if st.has(flags::STRIKE) {
                fill_rect(cv, cx, (ry + cells.h / 2.0).round(), w, 1.0, fg);
            }
            if st.has(flags::OVERLINE) {
                fill_rect(cv, cx, ry, w, 1.0, fg);
            }
        }
    }
    // Marks: a dot in the gutter at each prompt, coloured by how the command ended.
    paint_marks(cv, term, r, cells, colors);
    // The cursor, when the view shows the bottom.
    if term.cursor_visible() && term.display_offset() == 0 {
        let (crow, ccol) = term.cursor();
        let cx = x0 + ccol as f32 * cells.w;
        let cy = y0 + crow as f32 * cells.h;
        let row = term.view_row(crow, scratch);
        let cell = row.get(ccol).copied().unwrap_or_default();
        let cw = if cell.is_wide() { cells.w * 2.0 } else { cells.w };
        let color = colors.cursor;
        if !ov.active || !ov.focused {
            // Not typing here: a hollow block.
            let c = if ov.focused { color } else { fade(color, 0.6) };
            fill_rect(cv, cx, cy, cw, 1.0, c);
            fill_rect(cv, cx, cy + cells.h - 1.0, cw, 1.0, c);
            fill_rect(cv, cx, cy, 1.0, cells.h, c);
            fill_rect(cv, cx + cw - 1.0, cy, 1.0, cells.h, c);
        } else {
            match term.cursor_shape {
                CursorShape::Block => {
                    fill_rect(cv, cx, cy, cw, cells.h, color);
                    if cell.ch != ' ' {
                        let weight = if cell.style.has(flags::BOLD) { Weight::MonoBold } else { Weight::Mono };
                        let (_, under) = colors.cell(&cell.style, term);
                        if !draw_shape(cv, cell.ch, cx, cy, cw, cells.h, under) {
                            text.draw(cv, cell.ch.encode_utf8(&mut glyph), cx, cy + cells.base, cells.size, weight, under);
                        }
                    }
                }
                CursorShape::Bar => fill_rect(cv, cx, cy, 2.0, cells.h, color),
                CursorShape::Underline => fill_rect(cv, cx, cy + cells.h - 2.0, cw, 2.0, color),
            }
        }
    }
}

fn paint_marks(cv: &mut Canvas, term: &Term, r: R, cells: &Cells, colors: &Colors) {
    if term.is_alt_screen() {
        return;
    }
    let marks: Vec<_> = term.marks().copied().collect();
    for (k, m) in marks.iter().enumerate() {
        if m.kind != MarkKind::Prompt {
            continue;
        }
        let Some(i) = term.line_in_view(m.line) else { continue };
        // How did the command started at this prompt end?
        let mut ran = false;
        let mut code = None;
        for n in &marks[k + 1..] {
            match n.kind {
                MarkKind::Output => ran = true,
                MarkKind::Done(c) => {
                    code = Some(c);
                    break;
                }
                MarkKind::Prompt => break,
            }
        }
        // A prompt that ran nothing leaves no mark; the live prompt is hollow.
        let color = match (ran, code) {
            (true, Some(0)) => fade(colors.ok, 0.85),
            (true, Some(_)) => colors.danger,
            (true, None) => colors.accent,
            (false, Some(_)) => continue,
            (false, None) => fade(colors.muted, 0.7),
        };
        let cy = r.1 + i as f32 * cells.h + (cells.h / 2.0).round();
        fill_rect(cv, r.0 + 2.0, cy - 2.0, 4.0, 4.0, color);
    }
}

// ---------- line drawing ----------

/// Weights of a box drawing character's four arms: up, down, left, right
/// (0 none, 1 light, 2 heavy, 3 double).
fn arms(c: char) -> Option<[u8; 4]> {
    let a = |s: &str| {
        let b = s.as_bytes();
        Some([b[0] - b'0', b[1] - b'0', b[2] - b'0', b[3] - b'0'])
    };
    match c {
        '─' => a("0011"),
        '━' => a("0022"),
        '│' => a("1100"),
        '┃' => a("2200"),
        '┌' | '╭' => a("0101"),
        '┐' | '╮' => a("0110"),
        '└' | '╰' => a("1001"),
        '┘' | '╯' => a("1010"),
        '┏' => a("0202"),
        '┓' => a("0220"),
        '┗' => a("2002"),
        '┛' => a("2020"),
        '├' => a("1101"),
        '┤' => a("1110"),
        '┬' => a("0111"),
        '┴' => a("1011"),
        '┼' => a("1111"),
        '┣' => a("2202"),
        '┫' => a("2220"),
        '┳' => a("0222"),
        '┻' => a("2022"),
        '╋' => a("2222"),
        '═' => a("0033"),
        '║' => a("3300"),
        '╔' => a("0303"),
        '╗' => a("0330"),
        '╚' => a("3003"),
        '╝' => a("3030"),
        '╠' => a("3303"),
        '╣' => a("3330"),
        '╦' => a("0333"),
        '╩' => a("3033"),
        '╬' => a("3333"),
        '╴' => a("0010"),
        '╵' => a("1000"),
        '╶' => a("0001"),
        '╷' => a("0100"),
        _ => None,
    }
}

/// Draws box drawing and block characters as shapes filling their cell, so
/// lines join across cells at any line height. False for other characters.
pub fn draw_shape(cv: &mut Canvas, c: char, x: f32, y: f32, w: f32, h: f32, color: Color) -> bool {
    let (x, y, w, h) = (x.round(), y.round(), w.round(), h.round());
    if let Some([up, down, left, right]) = arms(c) {
        let t = (w / 8.0).round().max(1.0);
        let cx = (x + (w - t) / 2.0).floor();
        let cy = (y + (h - t) / 2.0).floor();
        let thick = |k: u8| match k {
            0 => 0.0,
            2 => t * 2.0,
            _ => t,
        };
        let (x1, y1) = (x + w, y + h);
        let fill = |cv: &mut Canvas, x0: f32, y0: f32, x1: f32, y1: f32| {
            if x1 > x0 && y1 > y0 {
                fill_rect(cv, x0, y0, x1 - x0, y1 - y0, color);
            }
        };
        if up == 3 || down == 3 || left == 3 || right == 3 {
            // Double lines: two light lines `t` apart on each side of the
            // center; at a corner the inner lines meet the inner lines and
            // the outer ones the outer ones.
            let (l, r, u, d) = (left > 0, right > 0, up > 0, down > 0);
            let (vl, vr) = (cx - t, cx + t);
            let (ht, hb) = (cy - t, cy + t);
            if up > 0 {
                fill(cv, vl, y, vl + t, if l { cy } else { cy + 2.0 * t });
                fill(cv, vr, y, vr + t, if r { cy } else { cy + 2.0 * t });
            }
            if down > 0 {
                fill(cv, vl, if l { cy + t } else { cy - t }, vl + t, y1);
                fill(cv, vr, if r { cy + t } else { cy - t }, vr + t, y1);
            }
            if left > 0 {
                fill(cv, x, ht, if u { cx } else { cx + 2.0 * t }, ht + t);
                fill(cv, x, hb, if d { cx } else { cx + 2.0 * t }, hb + t);
            }
            if right > 0 {
                fill(cv, if u { cx + t } else { cx - t }, ht, x1, ht + t);
                fill(cv, if d { cx + t } else { cx - t }, hb, x1, hb + t);
            }
            return true;
        }
        // Light and heavy: every arm reaches across the center square, so
        // corners and joins are solid.
        let vt = thick(up).max(thick(down)).max(t);
        let ht = thick(left).max(thick(right)).max(t);
        let (sx, sy) = ((cx - (vt - t) / 2.0).floor(), (cy - (ht - t) / 2.0).floor());
        let band_x = |k: u8| (cx - (thick(k) - t) / 2.0).floor();
        let band_y = |k: u8| (cy - (thick(k) - t) / 2.0).floor();
        if up > 0 {
            fill(cv, band_x(up), y, band_x(up) + thick(up), sy + ht);
        }
        if down > 0 {
            fill(cv, band_x(down), sy, band_x(down) + thick(down), y1);
        }
        if left > 0 {
            fill(cv, x, band_y(left), sx + vt, band_y(left) + thick(left));
        }
        if right > 0 {
            fill(cv, sx, band_y(right), x1, band_y(right) + thick(right));
        }
        return true;
    }
    let eighth = |n: f32| (h * n / 8.0).round();
    match c {
        '█' => fill_rect(cv, x, y, w, h, color),
        '▀' => fill_rect(cv, x, y, w, eighth(4.0), color),
        '▄' => fill_rect(cv, x, y + eighth(4.0), w, h - eighth(4.0), color),
        '▌' => fill_rect(cv, x, y, (w / 2.0).round(), h, color),
        '▐' => fill_rect(cv, x + (w / 2.0).round(), y, w - (w / 2.0).round(), h, color),
        '░' => fill_rect(cv, x, y, w, h, fade(color, 0.25)),
        '▒' => fill_rect(cv, x, y, w, h, fade(color, 0.5)),
        '▓' => fill_rect(cv, x, y, w, h, fade(color, 0.75)),
        '▁'..='▇' => {
            let n = (c as u32 - '▁' as u32 + 1) as f32;
            let hh = eighth(n);
            fill_rect(cv, x, y + h - hh, w, hh, color);
        }
        '▉'..='▏' => {
            let n = 8.0 - (c as u32 - '▉' as u32 + 1) as f32;
            fill_rect(cv, x, y, (w * n / 8.0).round().max(1.0), h, color);
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_characters_have_arms() {
        assert_eq!(arms('┼'), Some([1, 1, 1, 1]));
        assert_eq!(arms('╔'), Some([0, 3, 0, 3]));
        assert_eq!(arms('a'), None);
    }
}
