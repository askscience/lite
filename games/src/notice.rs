//! The window a game shows instead of failing silently: what keeps it from the
//! graphics card and the command that fixes it, to copy ([`crate::graphics`]).

use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::fill_rrect;
use lite_ui::clipboard::Clipboard;
use lite_ui::keys::code;
use lite_ui::{dialog, i18n, icon, inside, theme, Canvas, Key, Text, Weight, R};

use crate::graphics::{Advice, Trouble};

/// The game that asks: its name and its app id (the window's too).
#[derive(Clone, Copy)]
pub struct Game {
    pub name: &'static str,
    pub app: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Close,
    /// Start the game again (after the fix, or on the processor).
    Again,
}

const W: f32 = 500.0;
const PAD: f32 = 24.0;
const SIZE: f32 = 14.0;
const LINE: f32 = 20.0;
const BOX_H: f32 = 40.0;

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Copy,
    Close,
    Again,
}

struct Notice {
    game: Game,
    advice: Advice,
    text: Text,
    size: (f32, f32),
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
    copied: bool,
    /// Kept: a copied text lives as long as its owner.
    clipboard: Option<Clipboard>,
    choice: std::rc::Rc<std::cell::Cell<Choice>>,
}

fn w(key: &str) -> &'static str {
    i18n::tn("lite.games", key)
}

/// The paragraphs over and under the command.
fn words(game: Game, a: &Advice) -> (String, Vec<String>, String) {
    let title = i18n::tf(if a.trouble == Trouble::Software { "lite.games.slowTitle" } else { "lite.games.title" }, &[("game", game.name)]);
    let card = if a.cards.is_empty() { w("card").to_string() } else { a.cards.clone() };
    let why = |key: &str| i18n::tf(&format!("lite.games.{key}"), &[("card", &card), ("game", game.name)]);
    let mut lines = vec![match a.trouble {
        Trouble::NoCard => why("noCard"),
        Trouble::NoDriver => why("noDriver"),
        Trouble::NoAccess => why("noAccess"),
        Trouble::NoLibraries => why("noLibraries"),
        Trouble::Software => why("software"),
    }];
    let mut after = String::new();
    if a.command.is_some() {
        lines.push(w("run").to_string());
        after = match a.trouble {
            Trouble::NoDriver => w("restart").to_string(),
            Trouble::NoAccess => w("logout").to_string(),
            _ => String::new(),
        };
    } else if matches!(a.trouble, Trouble::NoDriver | Trouble::NoLibraries) {
        lines.push(w("byHand").to_string());
    }
    (title, lines, after)
}

impl Notice {
    /// Paints from the top, or only measures; the height it takes.
    fn draw(&mut self, cv: &mut Canvas) -> f32 {
        let th = theme::current();
        let (ink, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let width = self.size.0 - 2.0 * PAD;
        let (title, lines, after) = words(self.game, &self.advice);
        self.hits.clear();
        let mut cuts = Vec::new();
        icon::draw(cv, "ui/warning", PAD + 11.0, 74.0, 22.0, th.color("palette.accent"));
        self.text.wrap(&title, 17.0, Weight::Medium, width - 34.0, &mut cuts);
        let mut y = 80.0;
        for (a, b) in &cuts {
            self.text.draw(cv, title[*a..*b].trim_end(), PAD + 34.0, y, 17.0, Weight::Medium, ink);
            y += theme::line(23.0);
        }
        y += 8.0;
        let step = theme::line(LINE);
        let mut para = |me: &mut Text, cv: &mut Canvas, s: &str, y: f32, color| {
            me.wrap(s, SIZE, Weight::Regular, width, &mut cuts);
            for (i, (a, b)) in cuts.iter().enumerate() {
                me.draw(cv, s[*a..*b].trim_end(), PAD, (y + (step - LINE) / 2.0 + i as f32 * step).round(), SIZE, Weight::Regular, color);
            }
            y + cuts.len() as f32 * step + 6.0
        };
        for l in &lines {
            y = para(&mut self.text, cv, l, y, ink);
        }
        if let Some(command) = self.advice.command.clone() {
            let label = w(if self.copied { "copied" } else { "copy" });
            let b = Button::new(label, ButtonKind::Secondary);
            let bw = b.width(&self.text);
            // The command may be long: it wraps in its box.
            let mut cuts = Vec::new();
            self.text.wrap(&command, 13.0, Weight::Mono, width - bw - 34.0, &mut cuts);
            let step = theme::line(18.0);
            let h = (cuts.len() as f32 * step + 20.0).max(BOX_H);
            let r = (PAD, y - 8.0, width, h);
            fill_rrect(cv, r.0, r.1, r.2, r.3, 10.0, th.color("control.field"));
            for (i, (a, b)) in cuts.iter().enumerate() {
                let top = r.1 + (h - cuts.len() as f32 * step) / 2.0;
                self.text.draw(cv, command[*a..*b].trim_end(), PAD + 14.0, top + 4.0 + step / 2.0 + i as f32 * step, 13.0, Weight::Mono, ink);
            }
            let br = (r.0 + r.2 - bw - 6.0, r.1 + (h - 28.0) / 2.0, bw, 28.0);
            let over = self.over(Hit::Copy);
            b.paint(cv, &mut self.text, br, over);
            self.hits.push((br, Hit::Copy));
            y = r.1 + h + 22.0;
            if !after.is_empty() {
                y = para(&mut self.text, cv, &after, y, muted);
            }
        }
        y += 10.0 + dialog::BUTTON_H + 18.0;
        let again = w(if self.advice.trouble == Trouble::Software { "playAnyway" } else { "tryAgain" });
        let labels = [i18n::t("common.close"), again];
        let rects = dialog::buttons(&self.text, (0.0, 0.0, self.size.0, self.size.1.max(y)), &labels);
        for (i, r) in rects.into_iter().enumerate() {
            let (hit, kind) = if i == 0 { (Hit::Close, ButtonKind::Secondary) } else { (Hit::Again, ButtonKind::Primary) };
            let over = self.over(hit);
            Button::new(labels[i], kind).paint(cv, &mut self.text, r, over);
            self.hits.push((r, hit));
        }
        y
    }

    fn over(&self, hit: Hit) -> f32 {
        if self.hover == Some(hit) {
            1.0
        } else {
            0.0
        }
    }

    fn act(&mut self, cx: &mut Cx<Self>, id: Id, hit: Hit) {
        match hit {
            Hit::Copy => {
                self.clipboard = self.clipboard.take().or_else(Clipboard::connect);
                if let (Some(c), Some(command)) = (&mut self.clipboard, &self.advice.command) {
                    c.set(command.clone());
                    self.copied = true;
                    cx.mark(id);
                }
            }
            Hit::Close => cx.quit(),
            Hit::Again => {
                self.choice.set(Choice::Again);
                cx.quit();
            }
        }
    }
}

impl App for Notice {
    fn configured(&mut self, _cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.size = (w as f32, h as f32);
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        cv.fill(theme::current().color("palette.panel"));
        self.draw(cv);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let hover = match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } => self.hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h),
            Pointer::Leave => None,
            _ => return,
        };
        if hover != self.hover {
            self.hover = hover;
            cx.mark(id);
        }
        if let (Pointer::Press { button: BTN_LEFT, .. }, Some(hit)) = (ev, hover) {
            self.act(cx, id, hit);
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        match k.code {
            code::ESC => cx.quit(),
            code::ENTER => {
                self.choice.set(Choice::Again);
                cx.quit();
            }
            _ => {}
        }
    }

    // Another program pastes: the clipboard answers it.
    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        self.clipboard.iter().map(|c| c.fd()).collect()
    }

    fn fd_ready(&mut self, _cx: &mut Cx<Self>, _index: usize) {
        if let Some(c) = &mut self.clipboard {
            c.dispatch();
        }
    }
}

fn notice(game: Game, advice: Advice, width: f32) -> Notice {
    Notice { game, advice, text: Text::new(), size: (width, 0.0), hits: Vec::new(), hover: None, copied: false, clipboard: None, choice: std::rc::Rc::new(std::cell::Cell::new(Choice::Close)) }
}

/// The height the window needs: its contents painted on nothing.
fn height(n: &mut Notice) -> f32 {
    let Some(mut pm) = lite_ui::tiny_skia::Pixmap::new(1, 1) else { return 320.0 };
    n.draw(&mut Canvas::new(pm.as_mut(), 0, 1 << 24, n.size.0 as u32, u32::MAX >> 2))
}

/// Shows the window and waits for the answer.
pub fn show(game: Game, advice: Advice) -> Choice {
    lite_core::theme::init();
    load_strings();
    theme::current();
    let width = theme::line(W);
    let mut n = notice(game, advice, width);
    let h = height(&mut n);
    let choice = n.choice.clone();
    app::run(&format!("{}-notice", game.app), move |cx: &mut Cx<Notice>| {
        let id = cx.open_window(WindowSpec { app_id: game.app, title: game.name.to_string(), size: (width as u32, h as u32), min_size: (320, 240) });
        cx.set_window_controls(id, Some(26.0));
        n
    });
    choice.get()
}

const EN: &str = include_str!("../i18n/en.json");
const CATALOGS: &[(&str, &str)] = &[
    ("bg", include_str!("../i18n/bg.json")),
    ("cs", include_str!("../i18n/cs.json")),
    ("da", include_str!("../i18n/da.json")),
    ("de", include_str!("../i18n/de.json")),
    ("el", include_str!("../i18n/el.json")),
    ("es", include_str!("../i18n/es.json")),
    ("et", include_str!("../i18n/et.json")),
    ("fi", include_str!("../i18n/fi.json")),
    ("fr", include_str!("../i18n/fr.json")),
    ("ga", include_str!("../i18n/ga.json")),
    ("hr", include_str!("../i18n/hr.json")),
    ("hu", include_str!("../i18n/hu.json")),
    ("it", include_str!("../i18n/it.json")),
    ("lt", include_str!("../i18n/lt.json")),
    ("lv", include_str!("../i18n/lv.json")),
    ("mt", include_str!("../i18n/mt.json")),
    ("nl", include_str!("../i18n/nl.json")),
    ("pl", include_str!("../i18n/pl.json")),
    ("pt", include_str!("../i18n/pt.json")),
    ("ro", include_str!("../i18n/ro.json")),
    ("ru", include_str!("../i18n/ru.json")),
    ("sk", include_str!("../i18n/sk.json")),
    ("sl", include_str!("../i18n/sl.json")),
    ("sv", include_str!("../i18n/sv.json")),
    ("uk", include_str!("../i18n/uk.json")),
];

/// The words are in the program: a game's own catalogs may be what is missing.
fn load_strings() {
    lite_ui::chrome::load_strings();
    let lang = i18n::language();
    i18n::load_str(EN, CATALOGS.iter().find(|(c, _)| *c == lang).map(|(_, s)| *s));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_trouble_has_its_words_and_fits() {
        i18n::load_str(EN, None);
        let game = Game { name: "Oorbit", app: "lite-oorbit" };
        for trouble in [Trouble::NoCard, Trouble::NoDriver, Trouble::NoAccess, Trouble::NoLibraries, Trouble::Software] {
            for command in [None, Some("sudo apt install libegl1 libgl1-mesa-dri mesa-vulkan-drivers".to_string())] {
                let a = Advice { trouble, cards: "AMD Radeon".into(), command: command.clone() };
                let (title, lines, _) = words(game, &a);
                assert!(title.contains("Oorbit") && lines.iter().all(|l| !l.is_empty() && !l.contains('{')), "{trouble:?}: {lines:?}");
                let mut n = notice(game, a, W);
                let h = height(&mut n);
                assert!((180.0..460.0).contains(&h), "{trouble:?}: {h}");
                assert_eq!(n.hits.len(), 2 + command.is_some() as usize);
            }
        }
    }

    #[test]
    fn every_language_has_every_word() {
        let en = keys(EN);
        for (lang, text) in CATALOGS {
            assert_eq!(keys(text), en, "{lang}");
        }
    }

    fn keys(json: &str) -> Vec<String> {
        json.lines().filter_map(|l| l.trim().strip_prefix('"')?.split('"').next().map(str::to_string)).collect()
    }
}
