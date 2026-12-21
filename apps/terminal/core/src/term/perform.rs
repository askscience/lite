//! The escape sequences: what `vte`'s parser hands over, applied to the
//! [`Term`]. The subset is xterm's as programs use it (vim, htop, tmux, less,
//! mc, readline, ncurses with `TERM=xterm-256color`).

use vte::{Params, Perform};

use super::cell::{flags, Color, Style};
use super::{events, CursorShape, MarkKind, MouseMode, Term};

/// DEC special graphics (`ESC ( 0`): the line drawing characters for 0x5f..=0x7e.
const DEC_GRAPHICS: [char; 32] = [
    '\u{a0}', '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻', '─', '⎼', '⎽', '├', '┤', '┴', '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
];

/// The `i`th parameter (its first value), or `default` when missing or 0.
fn arg(params: &Params, i: usize, default: u16) -> u16 {
    match params.iter().nth(i).and_then(|p| p.first().copied()) {
        Some(0) | None => default,
        Some(v) => v,
    }
}

/// The `i`th parameter as given (0 when missing).
fn raw(params: &Params, i: usize) -> u16 {
    params.iter().nth(i).and_then(|p| p.first().copied()).unwrap_or(0)
}

fn hex2(v: u8) -> String {
    format!("{v:02x}{v:02x}")
}

/// `rgb:rrrr/gggg/bbbb`, as xterm reports colours.
fn xcolor((r, g, b): (u8, u8, u8)) -> String {
    format!("rgb:{}/{}/{}", hex2(r), hex2(g), hex2(b))
}

/// An X colour spec: `rgb:r/g/b` (1 to 4 hex digits each) or `#rrggbb`.
fn parse_xcolor(s: &str) -> Option<(u8, u8, u8)> {
    if let Some(rest) = s.strip_prefix("rgb:") {
        let mut it = rest.split('/').map(|p| {
            let v = u32::from_str_radix(p, 16).ok()?;
            let max = (1u32 << (4 * p.len().clamp(1, 4))) - 1;
            Some((v * 255 / max) as u8)
        });
        return Some((it.next()??, it.next()??, it.next()??));
    }
    let hex = s.strip_prefix('#')?;
    if hex.len() == 6 {
        let v = u32::from_str_radix(hex, 16).ok()?;
        return Some(((v >> 16) as u8, (v >> 8) as u8, v as u8));
    }
    None
}

/// Standard base64 (OSC 52), ignoring anything outside the alphabet.
pub fn base64_decode(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for &c in s {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// `%XX` escapes in a `file://` path.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Term {
    fn set_mode(&mut self, private: bool, mode: u16, on: bool) {
        if !private {
            match mode {
                4 => self.modes.insert = on,
                20 => self.modes.newline = on,
                _ => {}
            }
            return;
        }
        match mode {
            1 => self.modes.app_cursor = on,
            5 => {
                self.modes.reverse = on;
                self.mark_all();
            }
            6 => {
                self.modes.origin = on;
                self.goto(0, 0);
            }
            7 => self.modes.autowrap = on,
            9 => self.modes.mouse = if on { MouseMode::X10 } else { MouseMode::Off },
            12 => self.modes.cursor_blink = on,
            25 => {
                self.modes.show_cursor = on;
                let r = self.cur.row;
                self.dirty(r);
            }
            47 => self.set_alt(on, false),
            1047 => {
                if !on && self.alt {
                    // Leaving 1047 clears the alternate screen.
                    self.erase_display(2);
                }
                self.set_alt(on, false);
            }
            1048 => {
                if on {
                    self.save_cursor()
                } else {
                    self.restore_cursor()
                }
            }
            1049 => {
                if on {
                    self.save_cursor();
                    self.set_alt(true, true);
                } else {
                    self.set_alt(false, false);
                    self.restore_cursor();
                }
            }
            1000 => self.modes.mouse = if on { MouseMode::Press } else { MouseMode::Off },
            1002 => self.modes.mouse = if on { MouseMode::Drag } else { MouseMode::Off },
            1003 => self.modes.mouse = if on { MouseMode::Motion } else { MouseMode::Off },
            1004 => self.modes.focus_events = on,
            1005 => self.modes.mouse_utf8 = on,
            1006 => self.modes.mouse_sgr = on,
            1007 => self.modes.alt_scroll = on,
            2004 => self.modes.bracketed_paste = on,
            2026 => {
                self.modes.sync = on;
                if !on {
                    // The frame is complete: show it whole.
                    self.mark_all();
                }
            }
            _ => {}
        }
        self.events |= events::MODES;
    }

    /// DECRQM: 1 set, 2 reset, 0 not recognized.
    fn mode_state(&self, private: bool, mode: u16) -> u8 {
        let m = &self.modes;
        let v = if private {
            match mode {
                1 => m.app_cursor,
                5 => m.reverse,
                6 => m.origin,
                7 => m.autowrap,
                12 => m.cursor_blink,
                25 => m.show_cursor,
                47 | 1047 | 1049 => self.alt,
                9 => m.mouse == MouseMode::X10,
                1000 => m.mouse == MouseMode::Press,
                1002 => m.mouse == MouseMode::Drag,
                1003 => m.mouse == MouseMode::Motion,
                1004 => m.focus_events,
                1005 => m.mouse_utf8,
                1006 => m.mouse_sgr,
                1007 => m.alt_scroll,
                2004 => m.bracketed_paste,
                2026 => m.sync,
                _ => return 0,
            }
        } else {
            match mode {
                4 => m.insert,
                20 => m.newline,
                _ => return 0,
            }
        };
        if v {
            1
        } else {
            2
        }
    }

    fn sgr(&mut self, params: &Params) {
        let mut st = self.cur.style;
        if params.is_empty() {
            st = Style { link: st.link, ..Style::default() };
        }
        let mut it = params.iter();
        while let Some(p) = it.next() {
            match p[0] {
                0 => st = Style { link: st.link, ..Style::default() },
                1 => st.flags |= flags::BOLD,
                2 => st.flags |= flags::DIM,
                3 => st.flags |= flags::ITALIC,
                4 => {
                    st.flags &= !flags::ANY_UNDERLINE;
                    st.flags |= match p.get(1).copied() {
                        Some(0) => 0,
                        Some(2) => flags::DOUBLE_UNDERLINE,
                        Some(3) => flags::CURLY_UNDERLINE,
                        _ => flags::UNDERLINE,
                    };
                }
                5 | 6 => st.flags |= flags::BLINK,
                7 => st.flags |= flags::INVERSE,
                8 => st.flags |= flags::HIDDEN,
                9 => st.flags |= flags::STRIKE,
                21 => {
                    st.flags &= !flags::ANY_UNDERLINE;
                    st.flags |= flags::DOUBLE_UNDERLINE;
                }
                22 => st.flags &= !(flags::BOLD | flags::DIM),
                23 => st.flags &= !flags::ITALIC,
                24 => st.flags &= !flags::ANY_UNDERLINE,
                25 => st.flags &= !flags::BLINK,
                27 => st.flags &= !flags::INVERSE,
                28 => st.flags &= !flags::HIDDEN,
                29 => st.flags &= !flags::STRIKE,
                53 => st.flags |= flags::OVERLINE,
                55 => st.flags &= !flags::OVERLINE,
                n @ 30..=37 => st.fg = Color::indexed((n - 30) as u8),
                38 => {
                    if let Some(c) = extended_color(p, &mut it) {
                        st.fg = c;
                    }
                }
                39 => st.fg = Color::DEFAULT,
                n @ 40..=47 => st.bg = Color::indexed((n - 40) as u8),
                48 => {
                    if let Some(c) = extended_color(p, &mut it) {
                        st.bg = c;
                    }
                }
                49 => st.bg = Color::DEFAULT,
                58 => {
                    // Underline colour: parsed so its numbers are not read as SGRs.
                    let _ = extended_color(p, &mut it);
                }
                n @ 90..=97 => st.fg = Color::indexed((n - 90 + 8) as u8),
                n @ 100..=107 => st.bg = Color::indexed((n - 100 + 8) as u8),
                _ => {}
            }
        }
        self.cur.style = st;
    }

    fn osc(&mut self, params: &[&[u8]], bell: bool) {
        let Some(code) = params.first().and_then(|p| std::str::from_utf8(p).ok()) else { return };
        let end = if bell { "\x07" } else { "\x1b\\" };
        let rest = || params[1..].iter().map(|p| String::from_utf8_lossy(p)).collect::<Vec<_>>().join(";");
        match code {
            "0" | "2" => {
                let t: String = rest().chars().filter(|c| !c.is_control()).take(256).collect();
                if t != self.title {
                    self.title = t;
                    self.events |= events::TITLE;
                }
            }
            "4" => {
                for pair in params[1..].chunks(2) {
                    let (Some(i), Some(spec)) = (pair.first(), pair.get(1)) else { break };
                    let Some(i) = std::str::from_utf8(i).ok().and_then(|s| s.parse::<u8>().ok()) else { continue };
                    if let Some(c) = std::str::from_utf8(spec).ok().and_then(parse_xcolor) {
                        self.palette.push((i, c));
                        self.mark_all();
                    }
                }
            }
            "7" => {
                let uri = rest();
                let path = match uri.strip_prefix("file://") {
                    Some(after) => after.find('/').map(|i| percent_decode(&after[i..])),
                    None => uri.starts_with('/').then(|| uri.clone()),
                };
                if let Some(p) = path.filter(|p| !p.is_empty()) {
                    if self.cwd.as_deref() != Some(&p) {
                        self.cwd = Some(p);
                        self.events |= events::CWD;
                    }
                }
            }
            "8" => {
                let uri = params.get(2).map(|p| String::from_utf8_lossy(p).into_owned()).unwrap_or_default();
                // An URI split by ';' (they may hold it) comes back whole.
                let uri = if params.len() > 3 { params[2..].iter().map(|p| String::from_utf8_lossy(p)).collect::<Vec<_>>().join(";") } else { uri };
                self.cur.style.link = if uri.is_empty() { 0 } else { self.add_link(&uri) };
            }
            "10" | "11" | "12" => {
                if params.get(1).map(|p| *p == b"?").unwrap_or(false) {
                    let c = match code {
                        "10" => self.report_fg,
                        "11" => self.report_bg,
                        _ => self.report_cursor,
                    };
                    let s = format!("\x1b]{code};{}{end}", xcolor(c));
                    self.replies.extend_from_slice(s.as_bytes());
                }
            }
            "52" => {
                let Some(data) = params.get(2) else { return };
                if *data == b"?" {
                    // Reading the clipboard is never allowed.
                    return;
                }
                if let Some(text) = base64_decode(data).and_then(|b| String::from_utf8(b).ok()) {
                    self.clipboard = Some(text);
                    self.events |= events::CLIPBOARD;
                }
            }
            "104" => {
                self.palette.clear();
                self.mark_all();
            }
            "133" => {
                let kind = params.get(1).and_then(|p| p.first().copied());
                match kind {
                    Some(b'A') => self.add_mark(MarkKind::Prompt),
                    Some(b'C') => self.add_mark(MarkKind::Output),
                    Some(b'D') => {
                        let code = params.get(2).and_then(|p| std::str::from_utf8(p).ok()).and_then(|s| s.parse().ok()).unwrap_or(0);
                        self.add_mark(MarkKind::Done(code));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// `38;5;n`, `38;2;r;g;b` and their colon forms (`38:5:n`, `38:2::r:g:b`).
fn extended_color<'a>(p: &[u16], it: &mut impl Iterator<Item = &'a [u16]>) -> Option<Color> {
    if p.len() > 1 {
        return match p[1] {
            5 => p.get(2).map(|&i| Color::indexed(i as u8)),
            2 if p.len() >= 6 => Some(Color::rgb(p[3] as u8, p[4] as u8, p[5] as u8)),
            2 if p.len() == 5 => Some(Color::rgb(p[2] as u8, p[3] as u8, p[4] as u8)),
            _ => None,
        };
    }
    match it.next()?.first()? {
        5 => Some(Color::indexed(*it.next()?.first()? as u8)),
        2 => {
            let r = *it.next()?.first()?;
            let g = *it.next()?.first()?;
            let b = *it.next()?.first()?;
            Some(Color::rgb(r as u8, g as u8, b as u8))
        }
        _ => None,
    }
}

impl Perform for Term {
    #[inline]
    fn print(&mut self, c: char) {
        let c = if self.charsets.g[self.charsets.active] && ('\u{5f}'..='\u{7e}').contains(&c) { DEC_GRAPHICS[c as usize - 0x5f] } else { c };
        self.put_char(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x07 => self.events |= events::BELL,
            0x08 => {
                if self.cur.wrap_next {
                    self.cur.wrap_next = false;
                } else if self.cur.col > 0 {
                    self.cur.col -= 1;
                }
            }
            0x09 => {
                let mut c = self.cur.col + 1;
                while c < self.cols - 1 && !self.tabs[c] {
                    c += 1;
                }
                self.cur.col = c.min(self.cols - 1);
                self.cur.wrap_next = false;
            }
            0x0a..=0x0c => {
                self.linefeed();
                if self.modes.newline {
                    self.cur.col = 0;
                }
            }
            0x0d => {
                self.cur.col = 0;
                self.cur.wrap_next = false;
            }
            0x0e => self.charsets.active = 1,
            0x0f => self.charsets.active = 0,
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, inter: &[u8], _ignore: bool, action: char) {
        let private = inter.first() == Some(&b'?');
        let n = |i: usize| arg(params, i, 1) as usize;
        match (action, inter) {
            ('@', []) => self.insert_blanks(n(0)),
            ('A', []) => {
                let top = if self.cur.row >= self.top { self.top } else { 0 };
                self.cur.row = self.cur.row.saturating_sub(n(0)).max(top);
                self.cur.wrap_next = false;
            }
            ('B', []) | ('e', []) => {
                let bottom = if self.cur.row <= self.bottom { self.bottom } else { self.rows - 1 };
                self.cur.row = (self.cur.row + n(0)).min(bottom);
                self.cur.wrap_next = false;
            }
            ('C', []) | ('a', []) => {
                self.cur.col = (self.cur.col + n(0)).min(self.cols - 1);
                self.cur.wrap_next = false;
            }
            ('D', []) => {
                self.cur.col = self.cur.col.min(self.cols - 1).saturating_sub(n(0));
                self.cur.wrap_next = false;
            }
            ('E', []) => {
                let bottom = if self.cur.row <= self.bottom { self.bottom } else { self.rows - 1 };
                self.cur.row = (self.cur.row + n(0)).min(bottom);
                self.cur.col = 0;
                self.cur.wrap_next = false;
            }
            ('F', []) => {
                let top = if self.cur.row >= self.top { self.top } else { 0 };
                self.cur.row = self.cur.row.saturating_sub(n(0)).max(top);
                self.cur.col = 0;
                self.cur.wrap_next = false;
            }
            ('G', []) | ('`', []) => {
                self.cur.col = (n(0) - 1).min(self.cols - 1);
                self.cur.wrap_next = false;
            }
            ('H', []) | ('f', []) => self.goto(n(0) - 1, n(1) - 1),
            ('I', []) => {
                for _ in 0..n(0) {
                    self.execute(0x09);
                }
            }
            ('J', []) | ('J', [b'?']) => self.erase_display(raw(params, 0)),
            ('K', []) | ('K', [b'?']) => self.erase_line(raw(params, 0)),
            ('L', []) => self.insert_lines(n(0)),
            ('M', []) => self.delete_lines(n(0)),
            ('P', []) => self.delete_chars(n(0)),
            ('S', []) => self.scroll_up(n(0)),
            ('T', []) => self.scroll_down(n(0)),
            ('X', []) => {
                let (row, col) = (self.cur.row, self.cur.col.min(self.cols - 1));
                self.clear_cells(row, col, col + n(0));
                self.cur.wrap_next = false;
            }
            ('Z', []) => {
                for _ in 0..n(0) {
                    let mut c = self.cur.col.min(self.cols - 1);
                    while c > 0 {
                        c -= 1;
                        if self.tabs[c] {
                            break;
                        }
                    }
                    self.cur.col = c;
                }
                self.cur.wrap_next = false;
            }
            ('b', []) => {
                if let Some(c) = self.last_char {
                    for _ in 0..n(0).min(65535) {
                        self.put_char(c);
                    }
                }
            }
            ('c', []) => {
                if raw(params, 0) == 0 {
                    self.replies.extend_from_slice(b"\x1b[?62;22c");
                }
            }
            ('c', [b'>']) => self.replies.extend_from_slice(b"\x1b[>1;10;0c"),
            ('d', []) => {
                let col = self.cur.col;
                self.goto(n(0) - 1, col);
            }
            ('g', []) => match raw(params, 0) {
                0 => {
                    let c = self.cur.col.min(self.cols - 1);
                    self.tabs[c] = false;
                }
                3 => self.tabs.fill(false),
                _ => {}
            },
            ('h', _) | ('l', _) if inter.is_empty() || private => {
                let on = action == 'h';
                for p in params.iter() {
                    self.set_mode(private, p[0], on);
                }
            }
            ('m', []) => self.sgr(params),
            ('n', []) => match raw(params, 0) {
                5 => self.replies.extend_from_slice(b"\x1b[0n"),
                6 => {
                    let row = if self.modes.origin { self.cur.row - self.top } else { self.cur.row };
                    let s = format!("\x1b[{};{}R", row + 1, self.cur.col.min(self.cols - 1) + 1);
                    self.replies.extend_from_slice(s.as_bytes());
                }
                _ => {}
            },
            ('p', [b'!']) => {
                // DECSTR: a soft reset.
                self.modes = super::Modes::default();
                self.cur.style = Style::default();
                self.top = 0;
                self.bottom = self.rows - 1;
                self.charsets = Default::default();
                self.events |= events::MODES;
            }
            ('p', [b'$']) | ('p', [b'?', b'$']) => {
                let mode = raw(params, 0);
                let v = self.mode_state(private, mode);
                let s = format!("\x1b[{}{mode};{v}$y", if private { "?" } else { "" });
                self.replies.extend_from_slice(s.as_bytes());
            }
            ('q', [b' ']) => {
                let p = raw(params, 0);
                self.cursor_shape = match p {
                    3 | 4 => CursorShape::Underline,
                    5 | 6 => CursorShape::Bar,
                    _ => CursorShape::Block,
                };
                self.modes.cursor_blink = p == 0 || p % 2 == 1;
                let r = self.cur.row;
                self.dirty(r);
            }
            ('q', [b'>']) => {
                let s = format!("\x1bP>|lite-terminal({})\x1b\\", env!("CARGO_PKG_VERSION"));
                self.replies.extend_from_slice(s.as_bytes());
            }
            ('r', []) => {
                let top = arg(params, 0, 1) as usize - 1;
                let bottom = (arg(params, 1, self.rows as u16) as usize).min(self.rows) - 1;
                if top < bottom {
                    self.top = top;
                    self.bottom = bottom;
                    self.goto(0, 0);
                }
            }
            ('s', []) => self.save_cursor(),
            ('u', []) => self.restore_cursor(),
            ('t', []) => match raw(params, 0) {
                18 => {
                    let s = format!("\x1b[8;{};{}t", self.rows, self.cols);
                    self.replies.extend_from_slice(s.as_bytes());
                }
                22 => {
                    if self.title_stack.len() < 16 {
                        self.title_stack.push(self.title.clone());
                    }
                }
                23 => {
                    if let Some(t) = self.title_stack.pop() {
                        self.title = t;
                        self.events |= events::TITLE;
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, inter: &[u8], _ignore: bool, byte: u8) {
        match (inter, byte) {
            ([], b'7') => self.save_cursor(),
            ([], b'8') => self.restore_cursor(),
            ([], b'D') => self.linefeed(),
            ([], b'E') => {
                self.linefeed();
                self.cur.col = 0;
            }
            ([], b'H') => {
                let c = self.cur.col.min(self.cols - 1);
                self.tabs[c] = true;
            }
            ([], b'M') => self.reverse_index(),
            ([], b'c') => self.full_reset(),
            ([], b'=') => self.modes.app_keypad = true,
            ([], b'>') => self.modes.app_keypad = false,
            ([], b'Z') => self.replies.extend_from_slice(b"\x1b[?62;22c"),
            ([b'#'], b'8') => {
                for r in 0..self.rows {
                    for c in &mut self.grid[r].cells {
                        *c = super::Cell { ch: 'E', style: Style::default() };
                    }
                    self.dirty(r);
                }
            }
            ([g @ (b'(' | b')' | b'*' | b'+')], set) => {
                let i = (g - b'(') as usize;
                self.charsets.g[i] = set == b'0';
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], bell_terminated: bool) {
        self.osc(params, bell_terminated);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_base64() {
        assert_eq!(base64_decode(b"aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode(b"aGk").unwrap(), b"hi");
        assert!(base64_decode(b"a*b").is_none());
    }

    #[test]
    fn parses_x_colors() {
        assert_eq!(parse_xcolor("rgb:ff/80/00"), Some((255, 128, 0)));
        assert_eq!(parse_xcolor("rgb:ffff/0000/8080"), Some((255, 0, 128)));
        assert_eq!(parse_xcolor("#102030"), Some((16, 32, 48)));
        assert_eq!(parse_xcolor("red"), None);
    }

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(percent_decode("/home/a%20b"), "/home/a b");
        assert_eq!(percent_decode("/x%2"), "/x%2");
    }
}
