//! The emulator against the sequences programs send.

use super::*;

fn term(cols: usize, rows: usize) -> Term {
    Term::new(cols, rows, 1000)
}

/// Screen row `r` as text (trailing blanks cut).
fn row(t: &Term, r: usize) -> String {
    t.grid[r].text()
}

fn screen(t: &Term) -> Vec<String> {
    (0..t.rows).map(|r| row(t, r)).collect()
}

#[test]
fn prints_and_wraps() {
    let mut t = term(5, 3);
    t.feed(b"hello world");
    assert_eq!(screen(&t), ["hello", " worl", "d"]);
    assert!(t.grid[0].wrapped && t.grid[1].wrapped && !t.grid[2].wrapped);
    assert_eq!(t.cursor(), (2, 1));
}

#[test]
fn last_column_waits_to_wrap() {
    let mut t = term(5, 2);
    t.feed(b"abcde");
    assert_eq!(t.cursor(), (0, 4));
    assert!(t.cur.wrap_next);
    t.feed(b"\r\n");
    assert_eq!(t.cursor(), (1, 0));
    assert!(!t.grid[0].wrapped);
    // Without autowrap the last cell is overwritten.
    t.feed(b"\x1b[?7lxyzuvw");
    assert_eq!(row(&t, 1), "xyzuw");
}

#[test]
fn scrolls_into_the_history() {
    let mut t = term(10, 3);
    for i in 0..10 {
        t.feed(format!("line{i}\r\n").as_bytes());
    }
    assert_eq!(screen(&t), ["line8", "line9", ""]);
    assert_eq!(t.history_len(), 8);
    let mut s = Vec::new();
    let first = t.first_line();
    let (cells, _) = t.line_cells(first, &mut s).unwrap();
    assert_eq!(Row { cells: cells.to_vec(), wrapped: false }.text(), "line0");
    // The view scrolls back and stays on its text while output comes.
    assert!(t.scroll_view(2));
    assert_eq!(t.view_line(0), t.abs_line(0) - 2);
    let mut scratch = Vec::new();
    let top: String = t.view_row(0, &mut scratch).iter().map(|c| c.ch).collect();
    assert_eq!(top.trim_end(), "line6");
    t.feed(b"more\r\n");
    let top: String = t.view_row(0, &mut scratch).iter().map(|c| c.ch).collect();
    assert_eq!(top.trim_end(), "line6");
    assert!(t.scroll_to_bottom());
}

#[test]
fn history_is_capped() {
    let mut t = Term::new(10, 2, 5);
    for i in 0..20 {
        t.feed(format!("{i}\r\n").as_bytes());
    }
    assert_eq!(t.history_len(), 5);
    assert_eq!(t.first_line(), 14);
    t.clear_history();
    assert_eq!(t.history_len(), 0);
}

#[test]
fn moves_the_cursor() {
    let mut t = term(10, 5);
    t.feed(b"\x1b[3;4Hx");
    assert_eq!(row(&t, 2), "   x");
    t.feed(b"\x1b[2A\x1b[2Dy");
    assert_eq!(row(&t, 0), "  y");
    t.feed(b"\x1b[10;10H");
    assert_eq!(t.cursor(), (4, 9));
    t.feed(b"\x1b[H\x1b[5Cz\x1b[Gw");
    assert_eq!(row(&t, 0), "w y  z");
    t.feed(b"\x1b[4d\x1b[3`q");
    assert_eq!(row(&t, 3), "  q");
    t.feed(b"\x1b7\x1b[5;1H\x1b8r");
    assert_eq!(row(&t, 3), "  qr");
}

#[test]
fn erases() {
    let mut t = term(6, 3);
    t.feed(b"aaaaaa\r\nbbbbbb\r\ncccccc");
    t.feed(b"\x1b[2;3H\x1b[K");
    assert_eq!(screen(&t), ["aaaaaa", "bb", "cccccc"]);
    t.feed(b"\x1b[1K");
    assert_eq!(row(&t, 1), "");
    t.feed(b"\x1b[J");
    assert_eq!(screen(&t), ["aaaaaa", "", ""]);
    t.feed(b"\x1b[1;3H\x1b[2X");
    assert_eq!(row(&t, 0), "aa  aa");
    t.feed(b"\x1b[2J");
    assert_eq!(screen(&t), ["", "", ""]);
}

#[test]
fn erase_keeps_the_background() {
    let mut t = term(4, 1);
    t.feed(b"\x1b[44m\x1b[2K");
    assert_eq!(t.grid[0].cells[3].style.bg, Color::indexed(4));
}

#[test]
fn inserts_and_deletes() {
    let mut t = term(8, 4);
    t.feed(b"abcdef\x1b[1;3H\x1b[2@");
    assert_eq!(row(&t, 0), "ab  cdef");
    t.feed(b"\x1b[3P");
    assert_eq!(row(&t, 0), "abdef");
    t.feed(b"\r\n1\r\n2\r\n3\x1b[2;1H\x1b[L");
    assert_eq!(screen(&t), ["abdef", "", "1", "2"]);
    t.feed(b"\x1b[2M");
    assert_eq!(screen(&t), ["abdef", "2", "", ""]);
    // Insert mode.
    t.feed(b"\x1b[1;1H\x1b[4hXY\x1b[4l");
    assert_eq!(row(&t, 0), "XYabdef");
}

#[test]
fn scroll_regions() {
    let mut t = term(5, 5);
    t.feed(b"1\r\n2\r\n3\r\n4\r\n5");
    t.feed(b"\x1b[2;4r\x1b[4;1H\n");
    assert_eq!(screen(&t), ["1", "3", "4", "", "5"]);
    assert_eq!(t.history_len(), 0, "a partial region never feeds the history");
    t.feed(b"\x1b[2;1H\x1bM");
    assert_eq!(screen(&t), ["1", "", "3", "4", "5"]);
    t.feed(b"\x1b[S");
    assert_eq!(screen(&t), ["1", "3", "4", "", "5"]);
    t.feed(b"\x1b[T");
    assert_eq!(screen(&t), ["1", "", "3", "4", "5"]);
    // Origin mode puts the home inside the region.
    t.feed(b"\x1b[?6h\x1b[Hx\x1b[?6l");
    assert_eq!(row(&t, 1), "x");
    t.feed(b"\x1b[r");
    assert_eq!((t.top, t.bottom), (0, 4));
}

#[test]
fn colors_and_attributes() {
    let mut t = term(20, 1);
    t.feed(b"\x1b[1;31ma\x1b[38;5;200mb\x1b[38;2;1;2;3mc\x1b[48:2::9:8:7md\x1b[0;7;4:3me\x1b[mf\x1b[92;103mg");
    let c = &t.grid[0].cells;
    assert_eq!(c[0].style.fg, Color::indexed(1));
    assert!(c[0].style.has(flags::BOLD));
    assert_eq!(c[1].style.fg, Color::indexed(200));
    assert_eq!(c[2].style.fg, Color::rgb(1, 2, 3));
    assert_eq!(c[3].style.bg, Color::rgb(9, 8, 7));
    assert!(c[4].style.has(flags::INVERSE) && c[4].style.has(flags::CURLY_UNDERLINE));
    assert!(!c[4].style.has(flags::BOLD));
    assert_eq!(c[5].style, Style::default());
    assert_eq!((c[6].style.fg, c[6].style.bg), (Color::indexed(10), Color::indexed(11)));
}

#[test]
fn wide_characters() {
    let mut t = term(5, 2);
    t.feed("a中b".as_bytes());
    let c = &t.grid[0].cells;
    assert!(c[1].is_wide() && c[2].is_spacer());
    assert_eq!(c[3].ch, 'b');
    assert_eq!(t.cursor(), (0, 4));
    // No room for both halves at the edge: it wraps early.
    t.feed("文".as_bytes());
    assert_eq!(row(&t, 0), "a中b");
    assert_eq!(row(&t, 1), "文");
    assert!(t.grid[0].wrapped);
    // Overwriting one half clears the other.
    t.feed(b"\x1b[1;3Hx");
    assert_eq!(row(&t, 0), "a xb");
    assert!(!t.grid[0].cells[1].is_wide());
    // Combining marks take no cell.
    t.feed("\x1b[2;1He\u{301}".as_bytes());
    assert_eq!(t.cursor(), (1, 1));
}

#[test]
fn alternate_screen() {
    let mut t = term(10, 3);
    t.feed(b"shell$ ");
    t.feed(b"\x1b[?1049h");
    assert!(t.is_alt_screen());
    assert_eq!(screen(&t), ["", "", ""]);
    t.feed(b"\x1b[2;2Hvim");
    for _ in 0..5 {
        t.feed(b"\r\n");
    }
    assert_eq!(t.history_len(), 0, "the alternate screen never feeds the history");
    t.feed(b"\x1b[?1049l");
    assert!(!t.is_alt_screen());
    assert_eq!(row(&t, 0), "shell$");
    assert_eq!(t.cursor(), (0, 7));
    assert!(t.take_events() & events::SCREEN != 0);
}

#[test]
fn modes() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[?1h\x1b[?2004h\x1b[?1002h\x1b[?1006h\x1b[?1004h\x1b[?25l\x1b=");
    assert!(t.modes.app_cursor && t.modes.bracketed_paste && t.modes.mouse_sgr && t.modes.focus_events && t.modes.app_keypad);
    assert_eq!(t.modes.mouse, MouseMode::Drag);
    assert!(!t.cursor_visible());
    t.feed(b"\x1b[?1002l\x1b[?25h\x1b[6 q");
    assert_eq!(t.modes.mouse, MouseMode::Off);
    assert!(t.cursor_visible());
    assert_eq!(t.cursor_shape, CursorShape::Bar);
    t.feed(b"\x1b[?2004$p");
    assert_eq!(t.take_replies(), b"\x1b[?2004;1$y");
}

#[test]
fn replies_to_queries() {
    let mut t = term(10, 5);
    t.feed(b"\x1b[3;4H\x1b[6n\x1b[5n\x1b[c\x1b[>c");
    assert_eq!(String::from_utf8(t.take_replies()).unwrap(), "\x1b[3;4R\x1b[0n\x1b[?62;22c\x1b[>1;10;0c");
    t.report_bg = (0x12, 0x34, 0x56);
    t.feed(b"\x1b]11;?\x07");
    assert_eq!(String::from_utf8(t.take_replies()).unwrap(), "\x1b]11;rgb:1212/3434/5656\x07");
    t.feed(b"\x1b[18t");
    assert_eq!(t.take_replies(), b"\x1b[8;5;10t");
}

#[test]
fn titles_cwd_links_marks_and_clipboard() {
    let mut t = term(40, 3);
    t.feed(b"\x1b]2;vim file.txt\x07");
    assert_eq!(t.title(), "vim file.txt");
    t.feed(b"\x1b[22t\x1b]0;other\x1b\\\x1b[23t");
    assert_eq!(t.title(), "vim file.txt");
    t.feed(b"\x1b]7;file://host/home/a%20b\x07");
    assert_eq!(t.cwd(), Some("/home/a b"));
    t.feed(b"\x1b]8;id=1;https://x.example\x1b\\ab\x1b]8;;\x1b\\c");
    let l = t.grid[0].cells[0].style.link;
    assert_eq!(t.link(l), Some("https://x.example"));
    assert_eq!(t.grid[0].cells[2].style.link, 0);
    t.feed(b"\x1b]133;A\x07$ ls\r\n\x1b]133;C\x07out\r\n\x1b]133;D;2\x07");
    let kinds: Vec<MarkKind> = t.marks().map(|m| m.kind).collect();
    assert_eq!(kinds, [MarkKind::Prompt, MarkKind::Output, MarkKind::Done(2)]);
    t.feed(b"\x1b]52;c;aGVsbG8=\x07");
    assert_eq!(t.take_clipboard().as_deref(), Some("hello"));
    let ev = t.take_events();
    assert!(ev & events::TITLE != 0 && ev & events::CWD != 0 && ev & events::CLIPBOARD != 0 && ev & events::MARKS != 0);
    // `clear` erases the screen: the marks on it go too.
    t.feed(b"\x1b[H\x1b[2J");
    assert_eq!(t.marks().count(), 0);
}

#[test]
fn line_drawing_charset() {
    let mut t = term(10, 1);
    t.feed(b"\x1b(0lqk\x1b(Bq\x0e\x0f");
    assert_eq!(row(&t, 0), "┌─┐q");
    t.feed(b"\x1b)0\x0ex\x0fx");
    assert_eq!(row(&t, 0), "┌─┐q│x");
}

#[test]
fn tabs() {
    let mut t = term(30, 1);
    t.feed(b"a\tb\tc");
    assert_eq!(row(&t, 0), "a       b       c");
    t.feed(b"\x1b[3g\r\x1b[5C\x1bH\r\tx");
    assert_eq!(t.cursor(), (0, 6));
    t.feed(b"\x1b[Z");
    assert_eq!(t.cursor(), (0, 5));
}

#[test]
fn repeat_and_backspace() {
    let mut t = term(10, 1);
    t.feed(b"x\x1b[3b\x08\x08y");
    assert_eq!(row(&t, 0), "xxyx");
}

#[test]
fn resize_reflows_the_primary_screen() {
    let mut t = term(10, 4);
    t.feed(b"0123456789abcdef\r\n$ ");
    assert_eq!(screen(&t), ["0123456789", "abcdef", "$", ""]);
    t.resize(20, 4);
    assert_eq!(screen(&t), ["0123456789abcdef", "$", "", ""]);
    assert_eq!(t.cursor(), (1, 2));
    t.resize(6, 4);
    assert_eq!(screen(&t), ["012345", "6789ab", "cdef", "$"]);
    assert_eq!(t.cursor(), (3, 2));
    // Shorter: the top goes into the history, the cursor stays on screen.
    t.resize(6, 2);
    assert_eq!(screen(&t), ["cdef", "$"]);
    assert_eq!(t.history_len(), 2);
    // Taller: it comes back.
    t.resize(6, 4);
    assert_eq!(screen(&t), ["012345", "6789ab", "cdef", "$"]);
    assert_eq!(t.cursor(), (3, 2));
}

#[test]
fn resize_reflows_the_history() {
    let mut t = term(4, 2);
    t.feed(b"abcdefgh\r\nxy\r\n");
    assert_eq!(t.history_len(), 2);
    t.resize(8, 2);
    let text = t.text();
    assert!(text.starts_with("abcdefgh\nxy"), "{text:?}");
}

#[test]
fn resize_cuts_the_alternate_screen() {
    let mut t = term(10, 4);
    t.feed(b"\x1b[?1049h\x1b[4;1Hbottom");
    t.resize(5, 2);
    assert!(t.is_alt_screen());
    assert_eq!(t.cursor().0, 1);
    assert_eq!(row(&t, 1), "botto");
    t.feed(b"\x1b[?1049l");
    assert_eq!(t.rows(), 2);
}

#[test]
fn damage_follows_changes() {
    let mut t = term(10, 4);
    let mut d = Vec::new();
    t.take_damage(&mut d);
    t.feed(b"\x1b[3;1Hx");
    assert!(t.take_damage(&mut d));
    assert_eq!(d, [false, false, true, false]);
    assert!(!t.take_damage(&mut d));
    // A synchronized frame shows only when it ends.
    t.feed(b"\x1b[?2026h\x1b[1;1Hy");
    assert!(!t.take_damage(&mut d));
    t.feed(b"\x1b[?2026l");
    assert!(t.take_damage(&mut d));
    assert!(d.iter().all(|x| *x));
}

#[test]
fn split_sequences_across_reads() {
    let mut t = term(10, 2);
    for b in b"\x1b[31mred\x1b[0m \xe4\xb8\xad" {
        t.feed(&[*b]);
    }
    assert_eq!(row(&t, 0), "red 中");
    assert_eq!(t.grid[0].cells[0].style.fg, Color::indexed(1));
}

#[test]
fn full_reset() {
    let mut t = term(10, 2);
    t.feed(b"\x1b[?1049h\x1b[31mx\x1b[?25l\x1bc");
    assert!(!t.is_alt_screen());
    assert!(t.cursor_visible());
    assert_eq!(t.cur.style, Style::default());
    assert_eq!(screen(&t), ["", ""]);
}

#[test]
fn survives_garbage() {
    let mut t = term(7, 3);
    let mut seed = 12345u32;
    let mut buf = Vec::new();
    for _ in 0..200_000 {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let b = match seed % 7 {
            0 => 0x1b,
            1 => b'[',
            2 => b';',
            3 => (seed >> 8) as u8 % 10 + b'0',
            4 => (seed >> 8) as u8 % 64 + 0x40,
            _ => (seed >> 8) as u8,
        };
        buf.push(b);
    }
    t.feed(&buf);
    t.resize(3, 9);
    t.feed(&buf[..5000]);
    t.resize(11, 2);
    let (r, c) = t.cursor();
    assert!(r < t.rows() && c < t.cols());
}

#[test]
fn memory_stays_small() {
    let mut t = Term::new(80, 24, 5000);
    for i in 0..6000 {
        t.feed(format!("{i:05} some ordinary output of a command, forty-ish chars\r\n").as_bytes());
    }
    assert_eq!(t.history_len(), 5000);
    // 5000 lines of about 60 characters: well under 1.5 MB.
    assert!(t.memory() < 1_500_000, "{}", t.memory());
}

#[test]
fn marks_follow_a_reflow() {
    let mut t = term(20, 5);
    t.feed(b"\x1b]133;A\x07$ echo aaaaaaaaaaaaaaaa\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ");
    let before: Vec<(u64, MarkKind)> = t.marks().map(|m| (m.line, m.kind)).collect();
    assert_eq!(before[0].0, 0);
    t.resize(10, 5);
    let after: Vec<(u64, MarkKind)> = t.marks().map(|m| (m.line, m.kind)).collect();
    assert_eq!(after.len(), before.len());
    // Each mark is still on its text.
    let mut scratch = Vec::new();
    let mut lines = Vec::new();
    for l in t.first_line()..t.end_line() {
        let text: String = t.line_cells(l, &mut scratch).map(|(c, _)| c.iter().map(|c| c.ch).collect()).unwrap_or_default();
        lines.push((l, text));
    }
    let at = |p: &str| lines.iter().find(|(_, s)| s.starts_with(p)).map(|(l, _)| *l).unwrap();
    assert_eq!(after[0], (at("$ echo"), MarkKind::Prompt));
    assert_eq!(after[1], (at("out"), MarkKind::Output));
    assert!(at("out") > at("$ echo") + 1, "{lines:?}");
}
