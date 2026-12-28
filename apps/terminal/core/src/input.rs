//! What keys, the mouse, focus and pastes send to the program: xterm's
//! encodings, following the modes the program set.

use crate::term::{Modes, MouseMode};

/// A key, as the window decodes it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyCode {
    Char(char),
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// F1 to F12.
    F(u8),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl Mods {
    /// xterm's modifier parameter: 1 + shift + 2 alt + 4 ctrl (1 means none).
    fn param(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }

    fn any(self) -> bool {
        self.shift || self.alt || self.ctrl
    }
}

/// The bytes a key sends, or `None` for a key that sends nothing.
pub fn key(code: KeyCode, m: Mods, modes: &Modes) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let csi_mod = |out: &mut Vec<u8>, final_: u8, ss3: bool| {
        if m.any() {
            out.extend_from_slice(format!("\x1b[1;{}{}", m.param(), final_ as char).as_bytes());
        } else if ss3 {
            out.extend_from_slice(&[0x1b, b'O', final_]);
        } else {
            out.extend_from_slice(&[0x1b, b'[', final_]);
        }
    };
    let tilde = |out: &mut Vec<u8>, n: u8| {
        if m.any() {
            out.extend_from_slice(format!("\x1b[{n};{}~", m.param()).as_bytes());
        } else {
            out.extend_from_slice(format!("\x1b[{n}~").as_bytes());
        }
    };
    match code {
        KeyCode::Char(c) => {
            if m.ctrl {
                let b = ctrl_byte(c)?;
                if m.alt {
                    out.push(0x1b);
                }
                out.push(b);
            } else {
                if m.alt {
                    out.push(0x1b);
                }
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
        KeyCode::Enter => {
            if m.alt {
                out.push(0x1b);
            }
            out.extend_from_slice(if modes.newline { b"\r\n" } else { b"\r" });
        }
        KeyCode::Backspace => {
            if m.alt {
                out.push(0x1b);
            }
            out.push(if m.ctrl { 0x08 } else { 0x7f });
        }
        KeyCode::Tab => {
            if m.shift {
                out.extend_from_slice(b"\x1b[Z");
            } else {
                if m.alt {
                    out.push(0x1b);
                }
                out.push(b'\t');
            }
        }
        KeyCode::Escape => {
            if m.alt {
                out.push(0x1b);
            }
            out.push(0x1b);
        }
        KeyCode::Up => csi_mod(&mut out, b'A', modes.app_cursor),
        KeyCode::Down => csi_mod(&mut out, b'B', modes.app_cursor),
        KeyCode::Right => csi_mod(&mut out, b'C', modes.app_cursor),
        KeyCode::Left => csi_mod(&mut out, b'D', modes.app_cursor),
        KeyCode::Home => csi_mod(&mut out, b'H', modes.app_cursor),
        KeyCode::End => csi_mod(&mut out, b'F', modes.app_cursor),
        KeyCode::Insert => tilde(&mut out, 2),
        KeyCode::Delete => tilde(&mut out, 3),
        KeyCode::PageUp => tilde(&mut out, 5),
        KeyCode::PageDown => tilde(&mut out, 6),
        KeyCode::F(n @ 1..=4) => csi_mod(&mut out, b'P' + (n - 1), true),
        KeyCode::F(n @ 5..=12) => {
            const CODES: [u8; 8] = [15, 17, 18, 19, 20, 21, 23, 24];
            tilde(&mut out, CODES[(n - 5) as usize]);
        }
        KeyCode::F(_) => return None,
    }
    Some(out)
}

/// The control byte Ctrl and a key send (Ctrl+C is 3, Ctrl+[ is Escape).
fn ctrl_byte(c: char) -> Option<u8> {
    let c = c.to_ascii_lowercase();
    Some(match c {
        'a'..='z' => c as u8 - b'a' + 1,
        '@' | ' ' | '2' | '`' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' | '~' => 0x1e,
        '_' | '7' | '/' | '-' => 0x1f,
        '8' | '?' => 0x7f,
        _ => return None,
    })
}

/// Text to paste, wrapped for bracketed paste when the program asked for it.
/// Control characters in the text are dropped, so a paste can neither end the
/// bracket early nor press Ctrl+C; newlines become carriage returns, as typed.
pub fn paste(text: &str, modes: &Modes) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 12);
    if modes.bracketed_paste {
        out.extend_from_slice(b"\x1b[200~");
    }
    let mut prev_cr = false;
    for c in text.chars() {
        match c {
            '\n' => {
                if !prev_cr {
                    out.push(b'\r');
                }
            }
            c if c.is_control() && !matches!(c, '\t' | '\r') => {}
            c => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
        prev_cr = c == '\r';
    }
    if modes.bracketed_paste {
        out.extend_from_slice(b"\x1b[201~");
    }
    out
}

/// Focus in or out, for programs that asked (mode 1004).
pub fn focus(on: bool, modes: &Modes) -> Option<&'static [u8]> {
    modes.focus_events.then_some(if on { b"\x1b[I" } else { b"\x1b[O" })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    /// Motion with no button held.
    None,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

/// A mouse report for cell (col, row), both from 0, or `None` when the
/// program did not ask for this event.
pub fn mouse(button: Button, action: MouseAction, col: usize, row: usize, m: Mods, modes: &Modes) -> Option<Vec<u8>> {
    let wheel = matches!(button, Button::WheelUp | Button::WheelDown);
    let wanted = match modes.mouse {
        MouseMode::Off => false,
        MouseMode::X10 => action == MouseAction::Press,
        MouseMode::Press => action != MouseAction::Motion,
        MouseMode::Drag => action != MouseAction::Motion || button != Button::None,
        MouseMode::Motion => true,
    };
    if !wanted || (wheel && action == MouseAction::Release) {
        return None;
    }
    let mut code: u32 = match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
        Button::None => 3,
        Button::WheelUp => 64,
        Button::WheelDown => 65,
    };
    if modes.mouse != MouseMode::X10 {
        code += 4 * m.shift as u32 + 8 * m.alt as u32 + 16 * m.ctrl as u32;
    }
    if action == MouseAction::Motion {
        code += 32;
    }
    let (x, y) = (col as u32 + 1, row as u32 + 1);
    if modes.mouse_sgr {
        let end = if action == MouseAction::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    if action == MouseAction::Release {
        // The old encodings do not say which button went up.
        code = (code & !3) | 3;
    }
    let mut out = b"\x1b[M".to_vec();
    if modes.mouse_utf8 {
        for v in [code + 32, x + 32, y + 32] {
            let c = char::from_u32(v.min(2047))?;
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
    } else {
        if x > 223 || y > 223 {
            return None;
        }
        out.extend_from_slice(&[(code + 32) as u8, (x + 32) as u8, (y + 32) as u8]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: Option<Vec<u8>>) -> String {
        String::from_utf8(v.unwrap()).unwrap()
    }

    #[test]
    fn encodes_keys() {
        let m = Modes::default();
        let none = Mods::default();
        let ctrl = Mods { ctrl: true, ..none };
        let alt = Mods { alt: true, ..none };
        let shift = Mods { shift: true, ..none };
        assert_eq!(s(key(KeyCode::Char('a'), none, &m)), "a");
        assert_eq!(s(key(KeyCode::Char('c'), ctrl, &m)), "\x03");
        assert_eq!(s(key(KeyCode::Char('x'), alt, &m)), "\x1bx");
        assert_eq!(s(key(KeyCode::Up, none, &m)), "\x1b[A");
        assert_eq!(s(key(KeyCode::Right, ctrl, &m)), "\x1b[1;5C");
        assert_eq!(s(key(KeyCode::Delete, none, &m)), "\x1b[3~");
        assert_eq!(s(key(KeyCode::PageUp, shift, &m)), "\x1b[5;2~");
        assert_eq!(s(key(KeyCode::F(1), none, &m)), "\x1bOP");
        assert_eq!(s(key(KeyCode::F(5), none, &m)), "\x1b[15~");
        assert_eq!(s(key(KeyCode::F(12), ctrl, &m)), "\x1b[24;5~");
        assert_eq!(s(key(KeyCode::Tab, shift, &m)), "\x1b[Z");
        assert_eq!(s(key(KeyCode::Backspace, none, &m)), "\x7f");
        assert_eq!(s(key(KeyCode::Char('é'), none, &m)), "é");
        let app = Modes { app_cursor: true, ..Modes::default() };
        assert_eq!(s(key(KeyCode::Up, none, &app)), "\x1bOA");
        assert_eq!(s(key(KeyCode::Home, none, &app)), "\x1bOH");
    }

    #[test]
    fn wraps_pastes() {
        let m = Modes::default();
        assert_eq!(paste("a\nb", &m), b"a\rb");
        assert_eq!(paste("a\r\nb", &m), b"a\rb");
        let b = Modes { bracketed_paste: true, ..Modes::default() };
        assert_eq!(paste("x\x1b[201~y", &b), b"\x1b[200~x[201~y\x1b[201~");
        // Nor press keys: Ctrl+C would leave the bracket and run the rest.
        assert_eq!(paste("a\x03\x04\x1a\x7f\u{9b}b\tc", &m), b"ab\tc");
    }

    #[test]
    fn reports_the_mouse() {
        let none = Mods::default();
        let off = Modes::default();
        assert!(mouse(Button::Left, MouseAction::Press, 0, 0, none, &off).is_none());
        let sgr = Modes { mouse: MouseMode::Press, mouse_sgr: true, ..Modes::default() };
        assert_eq!(s(mouse(Button::Left, MouseAction::Press, 4, 2, none, &sgr)), "\x1b[<0;5;3M");
        assert_eq!(s(mouse(Button::Left, MouseAction::Release, 4, 2, none, &sgr)), "\x1b[<0;5;3m");
        assert!(mouse(Button::Left, MouseAction::Motion, 4, 2, none, &sgr).is_none());
        assert_eq!(s(mouse(Button::WheelDown, MouseAction::Press, 0, 0, none, &sgr)), "\x1b[<65;1;1M");
        let drag = Modes { mouse: MouseMode::Drag, ..Modes::default() };
        assert_eq!(mouse(Button::Left, MouseAction::Motion, 0, 0, none, &drag).unwrap(), b"\x1b[M@!!");
        assert!(mouse(Button::None, MouseAction::Motion, 0, 0, none, &drag).is_none());
        assert_eq!(mouse(Button::Right, MouseAction::Release, 1, 1, none, &drag).unwrap(), b"\x1b[M#\"\"");
    }

    #[test]
    fn reports_focus_only_when_asked() {
        assert!(focus(true, &Modes::default()).is_none());
        let m = Modes { focus_events: true, ..Modes::default() };
        assert_eq!(focus(false, &m), Some(&b"\x1b[O"[..]));
    }
}
