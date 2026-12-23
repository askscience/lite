//! Keys read through the compositor's XKB keymap: the user's layout, accents, dead
//! keys resolved by the compositor, and Ctrl shortcuts by letter on any layout.

use std::os::fd::OwnedFd;

use kbvm::lookup::LookupTable;
use kbvm::{GroupIndex, Keycode, ModifierMask};

const MOD_SHIFT: u32 = 1;
const MOD_LOCK: u32 = 2;
const MOD_CTRL: u32 = 4;
const MOD_ALT: u32 = 8;

/// Named keys, numbered like their evdev codes.
pub mod code {
    pub const ESC: u32 = 1;
    pub const BACKSPACE: u32 = 14;
    pub const TAB: u32 = 15;
    pub const ENTER: u32 = 28;
    pub const HOME: u32 = 102;
    pub const UP: u32 = 103;
    pub const PAGE_UP: u32 = 104;
    pub const LEFT: u32 = 105;
    pub const RIGHT: u32 = 106;
    pub const END: u32 = 107;
    pub const DOWN: u32 = 108;
    pub const PAGE_DOWN: u32 = 109;
    pub const DELETE: u32 = 111;
    /// F2 (rename in a file manager).
    pub const F2: u32 = 60;
    /// F3 (find the next match).
    pub const F3: u32 = 61;
    /// The other function keys and Insert, for programs that take every key
    /// (a terminal).
    pub const F1: u32 = 59;
    pub const F4: u32 = 62;
    pub const F5: u32 = 63;
    pub const F6: u32 = 64;
    pub const F7: u32 = 65;
    pub const F8: u32 = 66;
    pub const F9: u32 = 67;
    pub const F10: u32 = 68;
    pub const F11: u32 = 87;
    pub const F12: u32 = 88;
    pub const INSERT: u32 = 110;
    /// The key that opens the context menu.
    pub const MENU: u32 = 127;
}

/// One key press, decoded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    /// A named key (see [`code`]), or 0.
    pub code: u32,
    /// The text the key types, if any.
    pub ch: Option<char>,
    /// The key's plain ASCII keysym, for Ctrl shortcuts ('v' for Ctrl+V on any layout).
    pub letter: Option<char>,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Key {
    /// Whether holding the key should repeat it.
    pub fn repeats(&self) -> bool {
        if self.code != 0 {
            !matches!(self.code, code::ESC | code::ENTER | code::TAB)
        } else {
            self.ch.is_some_and(|c| !c.is_control())
        }
    }

    /// The typed character when it is text (not a control character, no Ctrl).
    pub fn text(&self) -> Option<char> {
        if self.ctrl {
            return None;
        }
        self.ch.filter(|c| !c.is_control())
    }
}

#[derive(Default)]
pub struct Keymap {
    table: Option<LookupTable>,
    mods: u32,
    group: u32,
    /// The layouts' names, when asked for.
    names: Option<Vec<String>>,
}

impl Keymap {
    /// Loads the keymap sent by `wl_keyboard.keymap` (format xkb_v1).
    pub fn load(&mut self, fd: OwnedFd, size: u32) {
        let file = std::fs::File::from(fd);
        let Ok(map) = (unsafe { memmap2::MmapOptions::new().len(size as usize).map_copy_read_only(&file) }) else { return };
        let bytes = &map[..];
        let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
        if let Some(n) = self.names.as_mut() {
            *n = layout_names(&String::from_utf8_lossy(bytes));
        }
        let ctx = kbvm::xkb::Context::default();
        let mut diags: Vec<kbvm::xkb::diagnostic::Diagnostic> = Vec::new();
        if let Ok(km) = ctx.keymap_from_bytes(&mut diags, None, bytes) {
            self.table = Some(km.to_builder().build_lookup_table());
        }
    }

    /// From `wl_keyboard.modifiers`. Whether the layout or Caps Lock changed.
    pub fn modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) -> bool {
        let old = (self.group, self.caps());
        self.mods = depressed | latched | locked;
        self.group = group;
        old != (self.group, self.caps())
    }

    /// Caps Lock is on.
    pub fn caps(&self) -> bool {
        self.mods & MOD_LOCK != 0
    }

    /// Keeps the layouts' names of the keymaps loaded from now on.
    pub fn name_layouts(&mut self) {
        self.names.get_or_insert_default();
    }

    /// The layouts' names and the one in use.
    pub fn layouts(&self) -> (&[String], usize) {
        (self.names.as_deref().unwrap_or(&[]), self.group as usize)
    }

    pub fn ctrl(&self) -> bool {
        self.mods & MOD_CTRL != 0
    }

    /// Whether Alt is held now (for Alt+click).
    pub fn alt(&self) -> bool {
        self.mods & MOD_ALT != 0
    }

    /// Whether Shift is held now (for Shift+click).
    pub fn shift(&self) -> bool {
        self.mods & MOD_SHIFT != 0
    }

    /// Decodes the evdev key `raw`.
    pub fn press(&self, raw: u32) -> Key {
        let ctrl = self.mods & MOD_CTRL != 0;
        let alt = self.mods & MOD_ALT != 0;
        let mut shift = self.mods & MOD_SHIFT != 0;
        let Some(t) = self.table.as_ref() else {
            return Key { code: fallback_code(raw), ch: fallback_char(raw), letter: fallback_char(raw), ctrl, shift, alt };
        };
        let mut code = 0;
        let mut ch = None;
        let mut letter = None;
        for k in t.lookup(GroupIndex(self.group), ModifierMask(self.mods), Keycode::from_evdev(raw)) {
            let sym = k.keysym().0;
            if code == 0 {
                code = match sym {
                    0xff1b => code::ESC,
                    0xff0d | 0xff8d => code::ENTER,
                    0xff08 => code::BACKSPACE,
                    0xffff | 0xff9f => code::DELETE,
                    0xff51 | 0xff96 => code::LEFT,
                    0xff53 | 0xff98 => code::RIGHT,
                    0xff52 | 0xff97 => code::UP,
                    0xff54 | 0xff99 => code::DOWN,
                    0xff50 | 0xff95 => code::HOME,
                    0xff57 | 0xff9c => code::END,
                    0xff55 | 0xff9a => code::PAGE_UP,
                    0xff56 | 0xff9b => code::PAGE_DOWN,
                    0xff09 => code::TAB,
                    0xffbf => code::F2,
                    0xffc0 => code::F3,
                    0xffbe => code::F1,
                    0xffc1 => code::F4,
                    0xffc2 => code::F5,
                    0xffc3 => code::F6,
                    0xffc4 => code::F7,
                    0xffc5 => code::F8,
                    0xffc6 => code::F9,
                    0xffc7 => code::F10,
                    0xffc8 => code::F11,
                    0xffc9 => code::F12,
                    0xff63 | 0xff9e => code::INSERT,
                    0xff67 => code::MENU,
                    0xfe20 => {
                        shift = true;
                        code::TAB // ISO_Left_Tab
                    }
                    _ => 0,
                };
            }
            if letter.is_none() && (0x20..0x7f).contains(&sym) {
                letter = Some(char::from(sym as u8));
            }
            if ch.is_none() {
                ch = k.char();
            }
        }
        Key { code, ch, letter, ctrl, shift, alt }
    }
}

/// The group names of an XKB keymap: `name[1]="Italian";` in its symbols, or
/// `name[Group1]=` as older libraries write it.
fn layout_names(map: &str) -> Vec<String> {
    let Some(at) = map.find("xkb_symbols") else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    for l in map[at..].lines().map(str::trim) {
        let Some(rest) = l.strip_prefix("name[") else {
            // The names come before the keys.
            if l.starts_with("key ") {
                break;
            }
            continue;
        };
        let Some((idx, rest)) = rest.split_once(']') else { continue };
        let (Ok(i), Some(v)) = (idx.trim_start_matches("Group").trim_start_matches("group").parse::<usize>(), rest.split('"').nth(1)) else { continue };
        if (1..=32).contains(&i) {
            if out.len() < i {
                out.resize(i, String::new());
            }
            out[i - 1] = v.to_string();
        }
    }
    out
}

/// Named keys by evdev code, before a keymap arrives.
fn fallback_code(raw: u32) -> u32 {
    match raw {
        1 | 14 | 15 | 28 | 102..=109 | 111 => raw,
        96 => code::ENTER,
        _ => 0,
    }
}

/// QWERTY letters and digits by evdev code, before a keymap arrives.
fn fallback_char(raw: u32) -> Option<char> {
    const ROW1: &str = "1234567890";
    const ROW2: &str = "qwertyuiop";
    const ROW3: &str = "asdfghjkl";
    const ROW4: &str = "zxcvbnm";
    match raw {
        2..=11 => ROW1.chars().nth((raw - 2) as usize),
        16..=25 => ROW2.chars().nth((raw - 16) as usize),
        30..=38 => ROW3.chars().nth((raw - 30) as usize),
        44..=50 => ROW4.chars().nth((raw - 44) as usize),
        57 => Some(' '),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_names_in_both_spellings() {
        let new = "xkb_types \"c\" { name[1]=\"no\"; };\nxkb_symbols \"pc+it+us:2\" {\n\tname[1]=\"Italian\";\n\tname[2]=\"English (US)\";\n\n\tkey <ESC> { [ Escape ] };\n";
        assert_eq!(layout_names(new), ["Italian", "English (US)"]);
        let old = "xkb_symbols \"pc+it\" {\n    name[Group1]=\"Italian\";\n    key <ESC> { [ Escape ] };\n";
        assert_eq!(layout_names(old), ["Italian"]);
        assert!(layout_names("").is_empty());
    }

    #[test]
    fn caps_and_group_changes_are_told() {
        let mut k = Keymap::default();
        assert!(!k.modifiers(1, 0, 0, 0));
        assert!(k.modifiers(0, 0, 2, 0) && k.caps());
        assert!(k.modifiers(0, 0, 2, 1));
    }
}
