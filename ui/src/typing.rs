//! Typing into other programs: a virtual keyboard, and what the program typed
//! into says about its text field.
//!
//! [`Typer`] works on a Wayland connection of its own (the app runtime keeps the
//! window's one to itself, like [`crate::clipboard`]):
//!
//! - `zwp_virtual_keyboard_v1` sends the keys, to whatever surface has the
//!   keyboard focus. The keymap is made here ([`Layout`]): plain US keys for
//!   ASCII, and the other characters asked for on key codes no program gives a
//!   meaning to. A character it lacks is added when it is typed.
//! - `zwp_input_method_v2` (when no other input method runs) tells when a text
//!   field takes the focus, whether it is a password, and the text around its
//!   caret ([`Typer::field`]), for programs that speak text-input. Nothing is
//!   grabbed or typed through it: a real keyboard keeps working as before.
//!
//! ```ignore
//! let mut typer = Typer::connect("àèìòù€")?;     // poll typer.fd() in App::fds
//! typer.text("Città");
//! typer.backspace(1);
//! // App::fd_ready: if typer.dispatch() { look at typer.field() }
//! ```

use std::io::Write;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::time::Instant;

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_keyboard::KeymapFormat, wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{ContentHint, ContentPurpose};
use wayland_protocols_misc::zwp_input_method_v2::client::{
    zwp_input_method_manager_v2::ZwpInputMethodManagerV2,
    zwp_input_method_v2::{self, ZwpInputMethodV2},
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};

use crate::keys::code;

// ---------- the keymap ----------

/// The US keys: evdev code, the character, and the one with Shift.
const US: [(u32, char, char); 47] = [
    (2, '1', '!'), (3, '2', '@'), (4, '3', '#'), (5, '4', '$'), (6, '5', '%'), (7, '6', '^'), (8, '7', '&'), (9, '8', '*'),
    (10, '9', '('), (11, '0', ')'), (12, '-', '_'), (13, '=', '+'), (16, 'q', 'Q'), (17, 'w', 'W'), (18, 'e', 'E'), (19, 'r', 'R'),
    (20, 't', 'T'), (21, 'y', 'Y'), (22, 'u', 'U'), (23, 'i', 'I'), (24, 'o', 'O'), (25, 'p', 'P'), (26, '[', '{'), (27, ']', '}'),
    (30, 'a', 'A'), (31, 's', 'S'), (32, 'd', 'D'), (33, 'f', 'F'), (34, 'g', 'G'), (35, 'h', 'H'), (36, 'j', 'J'), (37, 'k', 'K'),
    (38, 'l', 'L'), (39, ';', ':'), (40, '\'', '"'), (41, '`', '~'), (43, '\\', '|'), (44, 'z', 'Z'), (45, 'x', 'X'), (46, 'c', 'C'),
    (47, 'v', 'V'), (48, 'b', 'B'), (49, 'n', 'N'), (50, 'm', 'M'), (51, ',', '<'), (52, '.', '>'), (53, '/', '?'),
];

/// Keys with a name: evdev code, keysym.
const NAMED: [(u32, &str); 21] = [
    (code::ESC, "Escape"), (code::BACKSPACE, "BackSpace"), (code::TAB, "Tab"), (code::ENTER, "Return"),
    (57, "space"), (42, "Shift_L"), (29, "Control_L"), (56, "Alt_L"), (code::DELETE, "Delete"), (code::F5, "F5"), (code::F10, "F10"),
    (code::UP, "Up"), (code::DOWN, "Down"), (code::LEFT, "Left"), (code::RIGHT, "Right"),
    (code::HOME, "Home"), (code::END, "End"), (code::PAGE_UP, "Prior"), (code::PAGE_DOWN, "Next"), (code::F6, "F6"), (code::MENU, "Menu"),
];

/// Key codes for everything else: from F13 up to the last one XKB can name.
const FREE: std::ops::RangeInclusive<u32> = 183..=247;

const SPACE: u32 = 57;

/// The characters a [`Typer`] can type and the keys they are on.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    /// The free keys in use: the character, and the one with Shift.
    extra: Vec<(char, Option<char>)>,
}

impl Layout {
    /// The US keys and as many of `chars` as fit.
    pub fn new(chars: &str) -> Layout {
        let mut l = Layout::default();
        for c in chars.chars() {
            l.add(c);
        }
        l
    }

    /// The evdev code of the key that types `c`, and whether it needs Shift.
    pub fn key(&self, c: char) -> Option<(u32, bool)> {
        match c {
            ' ' => return Some((SPACE, false)),
            '\n' => return Some((code::ENTER, false)),
            '\t' => return Some((code::TAB, false)),
            _ => {}
        }
        if c.is_ascii() {
            return US.iter().find_map(|&(k, a, b)| if a == c { Some((k, false)) } else if b == c { Some((k, true)) } else { None });
        }
        self.extra.iter().zip(FREE).find_map(|(&(a, b), k)| if a == c { Some((k, false)) } else if b == Some(c) { Some((k, true)) } else { None })
    }

    /// Puts `c` on a free key, a letter with its capital. False when there is
    /// none left (or `c` cannot be typed).
    pub fn add(&mut self, c: char) -> bool {
        if self.key(c).is_some() {
            return true;
        }
        if c.is_ascii() || c.is_control() || self.extra.len() >= FREE.count() {
            return false;
        }
        let one = |mut it: Box<dyn Iterator<Item = char>>| it.next().filter(|_| it.next().is_none());
        let low = one(Box::new(c.to_lowercase())).unwrap_or(c);
        let up = one(Box::new(low.to_uppercase()));
        self.extra.push(match up {
            // `c` is one of a pair: both on one key.
            Some(u) if u != low && !u.is_ascii() && !low.is_ascii() && (c == low || c == u) => (low, Some(u)),
            _ => (c, None),
        });
        true
    }

    /// The layout as an XKB keymap that needs none of the system's XKB files.
    pub fn xkb(&self) -> String {
        use std::fmt::Write;
        let mut codes = String::new();
        let mut syms = String::new();
        let named = NAMED.iter().map(|&(k, s)| (k, s.to_string()));
        let sym = |c: char| format!("U{:04X}", c as u32);
        let us = US.iter().map(|&(k, a, b)| (k, format!("{}, {}", sym(a), sym(b))));
        let extra = self.extra.iter().zip(FREE).map(|(&(a, b), k)| (k, b.map_or(sym(a), |b| format!("{}, {}", sym(a), sym(b)))));
        for (k, s) in named.chain(us).chain(extra) {
            // XKB counts key codes from 8.
            let _ = writeln!(codes, "<K{k}> = {};", k + 8);
            let _ = writeln!(syms, "key <K{k}> {{ [ {s} ] }};");
        }
        format!(
            "xkb_keymap {{\n\
             xkb_keycodes \"lite\" {{\nminimum = 8;\nmaximum = 255;\n{codes}}};\n\
             xkb_types \"lite\" {{\n\
             type \"ONE_LEVEL\" {{ modifiers = none; level_name[Level1] = \"Any\"; }};\n\
             type \"TWO_LEVEL\" {{ modifiers = Shift; map[Shift] = Level2; level_name[Level1] = \"Base\"; level_name[Level2] = \"Shift\"; }};\n\
             type \"ALPHABETIC\" {{ modifiers = Shift; map[Shift] = Level2; level_name[Level1] = \"Base\"; level_name[Level2] = \"Caps\"; }};\n\
             }};\n\
             xkb_compatibility \"lite\" {{ interpret Any+AnyOf(all) {{ action = SetMods(modifiers=modMapMods,clearLocks); }}; }};\n\
             xkb_symbols \"lite\" {{\n{syms}modifier_map Shift {{ <K42> }};\nmodifier_map Control {{ <K29> }};\nmodifier_map Mod1 {{ <K56> }};\n}};\n\
             }};\n"
        )
    }
}

// ---------- the text field ----------

/// The text field with the focus, as its program describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextField {
    /// The text around the caret and the caret and selection anchor in it
    /// (bytes), when the program sends them.
    pub text: Option<(String, usize, usize)>,
    /// Not prose: a password, an address, a number, a terminal, or a field that
    /// asks not to be remembered.
    pub private: bool,
}

#[derive(Default)]
struct State {
    /// What the last `done` made current, and what came since.
    field: Option<TextField>,
    pending: Option<TextField>,
    /// How many fields took the focus so far (a field that opens again counts).
    activations: u32,
    activated: bool,
    changed: bool,
    unavailable: bool,
}

/// Whether a field with this purpose and these hints holds something other
/// than prose.
fn is_private(hint: ContentHint, purpose: ContentPurpose) -> bool {
    let secret = ContentHint::HiddenText | ContentHint::SensitiveData;
    hint.intersects(secret) || !matches!(purpose, ContentPurpose::Normal | ContentPurpose::Alpha | ContentPurpose::Name)
}

// ---------- the connection ----------

/// A virtual keyboard on a connection of its own.
pub struct Typer {
    conn: Connection,
    queue: EventQueue<State>,
    fd: OwnedFd,
    st: State,
    kb: ZwpVirtualKeyboardV1,
    im: Option<ZwpInputMethodV2>,
    layout: Layout,
    /// The characters it was set up for, kept when room must be made.
    base: String,
    start: Instant,
    /// The modifiers held with [`Typer::hold`].
    held: u32,
}

impl Typer {
    /// Connects, ready to type ASCII and `chars`. `None` when the compositor has
    /// no virtual keyboard or refuses it (a sandboxed program).
    pub fn connect(chars: &str) -> Option<Typer> {
        let conn = Connection::connect_to_env().ok()?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn).ok()?;
        let qh = queue.handle();
        let seat: WlSeat = globals.bind(&qh, 1..=7, ()).ok()?;
        let mgr: ZwpVirtualKeyboardManagerV1 = globals.bind(&qh, 1..=1, ()).ok()?;
        let kb = mgr.create_virtual_keyboard(&seat, &qh, ());
        let im = globals.bind::<ZwpInputMethodManagerV2, _, _>(&qh, 1..=1, ()).ok().map(|m| m.get_input_method(&seat, &qh, ()));
        let mut st = State::default();
        let fd = conn.backend().poll_fd().try_clone_to_owned().ok()?;
        queue.roundtrip(&mut st).ok()?;
        let mut t = Typer { conn, queue, fd, st, kb, im, layout: Layout::new(chars), base: chars.to_string(), start: Instant::now(), held: 0 };
        t.send_keymap()?;
        t.settle();
        Some(t)
    }

    /// The connection, to poll.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// The connection is readable: handles its events. True when the text field
    /// changed (another one, none, or its text). Errors when it is gone.
    pub fn dispatch(&mut self) -> Result<bool, String> {
        if let Some(g) = self.queue.prepare_read() {
            match g.read() {
                Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                r => {
                    r.map_err(|e| e.to_string())?;
                }
            }
        }
        self.queue.dispatch_pending(&mut self.st).map_err(|e| e.to_string())?;
        self.settle();
        Ok(std::mem::take(&mut self.st.changed))
    }

    /// Lets go of the input method when another program has the role.
    fn settle(&mut self) {
        if self.st.unavailable {
            if let Some(im) = self.im.take() {
                im.destroy();
            }
            self.st.field = None;
        }
        let _ = self.conn.flush();
    }

    /// The text field with the focus; `None` when there is none, or its program
    /// does not say.
    pub fn field(&self) -> Option<&TextField> {
        self.st.field.as_ref()
    }

    /// Moves each time a text field takes the focus.
    pub fn activations(&self) -> u32 {
        self.st.activations
    }

    /// Whether text fields are reported at all (no other input method runs).
    pub fn sees_fields(&self) -> bool {
        self.im.is_some()
    }

    /// Gets ready to type ASCII and `chars` (another layout).
    pub fn set_characters(&mut self, chars: &str) {
        if self.base != chars {
            self.base = chars.to_string();
            self.layout = Layout::new(chars);
            self.send_keymap();
            let _ = self.conn.flush();
        }
    }

    fn send_keymap(&mut self) -> Option<()> {
        let mut text = self.layout.xkb().into_bytes();
        text.push(0);
        let fd = rustix::fs::memfd_create("lite-keymap", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        let mut f = std::fs::File::from(fd);
        f.write_all(&text).ok()?;
        self.kb.keymap(KeymapFormat::XkbV1 as u32, f.as_fd(), text.len() as u32);
        // The file must stay open until the request is written.
        self.conn.flush().ok()
    }

    fn time(&self) -> u32 {
        self.start.elapsed().as_millis() as u32
    }

    fn tap(&self, key: u32) {
        let t = self.time();
        self.kb.key(t, key, 1);
        self.kb.key(t, key, 0);
    }

    fn shift(&self, on: bool) {
        self.kb.modifiers(on as u32, 0, 0, 0);
    }

    /// Types `s`.
    pub fn text(&mut self, s: &str) {
        self.make_room(s);
        let mut shifted = false;
        for c in s.chars() {
            let Some((key, shift)) = self.layout.key(c) else { continue };
            if shift != shifted {
                self.shift(shift);
                shifted = shift;
            }
            self.tap(key);
        }
        if shifted {
            self.shift(false);
        }
        let _ = self.conn.flush();
    }

    /// Adds the characters of `s` the keymap lacks; with no key left, drops the
    /// ones added before.
    fn make_room(&mut self, s: &str) {
        if s.chars().all(|c| self.layout.key(c).is_some()) {
            return;
        }
        if !s.chars().fold(true, |ok, c| self.layout.add(c) && ok) {
            self.layout = Layout::new(s);
            for c in self.base.chars() {
                self.layout.add(c);
            }
        }
        self.send_keymap();
    }

    /// Presses Backspace `n` times.
    pub fn backspace(&mut self, n: usize) {
        for _ in 0..n {
            self.tap(code::BACKSPACE);
        }
        let _ = self.conn.flush();
    }

    /// Holds down or lets go of the key with evdev code `key` (one of the keymap's).
    pub fn hold(&mut self, key: u32, down: bool) {
        self.kb.key(self.time(), key, down as u32);
        // Shift and Control count for the keys that follow only when told so.
        if let Some(bit) = [(42, 1), (29, 4), (56, 8)].iter().find(|m| m.0 == key).map(|m| m.1) {
            self.held = if down { self.held | bit } else { self.held & !bit };
            self.kb.modifiers(self.held, 0, 0, 0);
        }
        let _ = self.conn.flush();
    }

    /// Presses Enter, with Shift when `shift`.
    pub fn enter(&mut self, shift: bool) {
        if shift {
            self.shift(true);
        }
        self.tap(code::ENTER);
        if shift {
            self.shift(false);
        }
        let _ = self.conn.flush();
    }
}

impl Drop for Typer {
    fn drop(&mut self) {
        self.kb.destroy();
        if let Some(im) = self.im.take() {
            im.destroy();
        }
        let _ = self.conn.flush();
    }
}

impl Dispatch<ZwpInputMethodV2, ()> for State {
    fn event(st: &mut Self, _: &ZwpInputMethodV2, event: zwp_input_method_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use zwp_input_method_v2::Event;
        match event {
            // A field took the focus: everything about it comes again.
            Event::Activate => {
                st.pending = Some(TextField::default());
                st.activated = true;
            }
            Event::Deactivate => {
                st.pending = None;
                st.activated = false;
            }
            Event::SurroundingText { text, cursor, anchor } => {
                if let Some(f) = &mut st.pending {
                    f.text = Some((text, cursor as usize, anchor as usize));
                }
            }
            Event::ContentType { hint, purpose } => {
                if let Some(f) = &mut st.pending {
                    f.private = match (hint, purpose) {
                        (WEnum::Value(h), WEnum::Value(p)) => is_private(h, p),
                        // Something newer than this code: do not remember it.
                        _ => true,
                    };
                }
            }
            Event::Done => {
                if std::mem::take(&mut st.activated) {
                    st.activations = st.activations.wrapping_add(1);
                    st.changed = true;
                }
                if st.field != st.pending {
                    st.field.clone_from(&st.pending);
                    st.changed = true;
                }
            }
            Event::Unavailable => {
                st.unavailable = true;
                st.changed = true;
            }
            _ => {}
        }
    }
}

macro_rules! quiet {
    ($($iface:ty: $data:ty),*) => {$(
        impl Dispatch<$iface, $data> for State {
            fn event(_: &mut Self, _: &$iface, _: <$iface as Proxy>::Event, _: &$data, _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}
quiet!(WlRegistry: GlobalListContents, WlSeat: (), ZwpVirtualKeyboardManagerV1: (), ZwpVirtualKeyboardV1: (), ZwpInputMethodManagerV2: ());

#[cfg(test)]
mod tests {
    use super::*;
    use kbvm::{GroupIndex, Keycode, ModifierMask};

    #[test]
    fn letters_share_a_key_with_their_capital() {
        let l = Layout::new("èÈж€ß");
        assert_eq!(l.key('è'), Some((183, false)));
        assert_eq!(l.key('È'), Some((183, true)));
        assert_eq!(l.key('Ж'), Some((184, true)));
        assert_eq!(l.key('€'), Some((185, false)));
        assert_eq!(l.key('ß'), Some((186, false)), "no single capital: alone on its key");
        assert_eq!(l.key('a'), Some((30, false)));
        assert_eq!(l.key('?'), Some((53, true)));
        assert_eq!(l.key('ñ'), None);
    }

    #[test]
    fn free_keys_run_out() {
        let mut l = Layout::default();
        let n = (0x4e00..0x4e00 + 100).filter(|&c| l.add(char::from_u32(c).unwrap())).count();
        assert_eq!(n, 65);
        assert!(l.add('a') && !l.add('\u{7}'));
    }

    /// The keymap, read as a program does, types what the layout says.
    #[test]
    fn the_keymap_types_every_character() {
        let chars = "àèéìòùçñżґїŀ€«»…ςώضﻻ";
        let l = Layout::new(chars);
        let xkb = l.xkb();
        let mut diags: Vec<kbvm::xkb::diagnostic::Diagnostic> = Vec::new();
        let km = kbvm::xkb::Context::default().keymap_from_bytes(&mut diags, None, xkb.as_bytes()).expect("a valid keymap");
        let table = km.to_builder().build_lookup_table();
        let ascii: String = (0x21u8..0x7f).map(char::from).collect();
        for c in ascii.chars().chain(chars.chars()).chain(['È', 'Ż', 'Ї', ' ']) {
            let (key, shift) = l.key(c).unwrap_or_else(|| panic!("no key for {c}"));
            let got = table.lookup(GroupIndex(0), ModifierMask(shift as u32), Keycode::from_evdev(key)).into_iter().find_map(|k| k.char());
            assert_eq!(got, Some(c));
        }
        for (key, sym) in [(code::BACKSPACE, 0xff08), (code::ENTER, 0xff0d)] {
            let k = table.lookup(GroupIndex(0), ModifierMask(0), Keycode::from_evdev(key)).into_iter().next().unwrap();
            assert_eq!(k.keysym().0, sym);
        }
    }

    #[test]
    fn passwords_and_codes_are_private() {
        assert!(!is_private(ContentHint::Spellcheck, ContentPurpose::Normal));
        assert!(is_private(ContentHint::empty(), ContentPurpose::Password));
        assert!(is_private(ContentHint::empty(), ContentPurpose::Terminal));
        assert!(is_private(ContentHint::empty(), ContentPurpose::Url));
        assert!(is_private(ContentHint::HiddenText, ContentPurpose::Normal));
    }
}
