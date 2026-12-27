//! lite-settings: Lite's Settings window.
//!
//! A strip of pages in the window's top ([`nav::Group`]), a search that finds any setting
//! and jumps to it, and the page: the Overview ([`home`]), or a title with a chip for each
//! of its parts and their cards in one or two columns ([`cols`]), rows of a title, a
//! description and a control (`lite_ui::layout`). The colour is the wallpaper's.
//!
//! Every change is saved at once: the shell settings to
//! `~/.config/lite/settings.conf`, announced to the dock and the background
//! (`reload`); the look's keys (`icons.*`, `style.blur`,
//! `style.window_opacity`, the theme) to the user's theme, which every running
//! app follows; the language to `~/.config/lite/language`.
//!
//! The pages ([`pages`]) draw the shell's own settings; Network holds the
//! Tailscale assistant ([`tailscale`]), Assistant is LiteAura's Settings ›
//! Assistant on `lite_ai` ([`assistant`]), Voice is LiteAura's Settings ›
//! Voice for `lite_voice` ([`voice`]). Wi-Fi, Bluetooth and the sound devices
//! stay in the top bar's menus (lite-quick); their rows here open them, and switch them.
//!
//! `lite-settings [open|close|toggle] [CATEGORY]` controls the window;
//! `lite-settings tailscale [PORT[:HTTPS_PORT][/PATH]]`, `assistant`,
//! `music` (who writes AI songs), `images` (who draws), `voice` open those pages. `lite-settings --tailscale-daemon` and
//! `--ollama-daemon` are supervisors, not windows. With no argument (the
//! session starts it so) it waits for a message with no window.

mod assistant;
mod cols;
mod defaults;
mod display;
mod download;
mod first;
mod home;
mod input;
mod lock;
mod machine;
mod nav;
mod pages;
mod sync;
mod tailscale;
mod tools;
mod voice;

use std::time::{Duration, Instant};

use lite_core::apps::{self, App as DesktopApp};
use lite_core::settings::WindowMenu;
use lite_core::theme::{c, dim, fg};
use lite_core::{bus, Settings};
use lite_ui::anim::{self, Anim, Ease, Fades};
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::backdrop::Backdrops;
use lite_ui::canvas::clipped;
use lite_ui::chrome::{self, MenuEntry, Spot, Title};
use lite_ui::data;
use lite_ui::dialog::{DialogEvent, Prompt};
use lite_ui::feedback::Empty;
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Filter, Options};
use lite_ui::layout;
use lite_ui::menu::Menu;
use lite_ui::head::{self, Head};
use lite_ui::parts::{self, PageTitle};
use lite_ui::scroll::Scroll;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{i18n, icon, icons, inside, keys, theme, Canvas, Key, Text, R};
use serde_json::Value;

use assistant::AiHit;
use cols::Cols;
use display::ScreenHit;
use lock::Number;
use machine::{Ask, Machine};
use nav::{Cat, Found, Group, CATS, GROUPS, INDEX};
use sync::SyncHit;
use tools::ToolHit;
use tailscale::{Effect as TsEffect, TsHit};
use voice::VHit;

const APP: &str = bus::SETTINGS;
/// The widest a list of settings grows.
const COLUMN: f32 = 720.0;
/// A page's title: from the page's top, its size, the space under it; then the chips.
const TITLE_TOP: f32 = top::H + 6.0;
const TITLE: f32 = 30.0;
const TITLE_GAP: f32 = 14.0;
const CHIPS_GAP: f32 = 18.0;
const PAGE_FOOT: f32 = 30.0;
/// How long a found setting stays marked.
const FOUND_FOR: Duration = Duration::from_millis(1800);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Switch {
    Dock,
    Intellihide,
    /// Accent-tinted icons (the theme key `icons.tint`).
    Tint,
    /// Things glide instead of moving at once (against the theme key `style.reduced_motion`).
    Animations,
    /// The frost of bars and menus, where the graphics card does it (`style.blur`).
    Blur,
    Mute,
    LockOnSuspend,
    Clipboard,
    ClipboardKeep,
    LockMusic,
    LockNotifications,
    // The touchpad and the mouse.
    Tap,
    PadNatural,
    Typing,
    MouseNatural,
    LeftHanded,
    // Sync, and what it takes.
    Sync,
    SyncSettings,
    SyncThemes,
    SyncAi,
    SyncKeys,
    SyncBookmarks,
    SyncHistory,
    SyncPasswords,
    /// The wallpaper that can move does.
    WallpaperMoves,
    // The machine's radios, Tailscale, the assistant.
    Wifi,
    Bluetooth,
    Tailscale,
    Ai,
}

pub const SWITCHES: [Switch; 29] = [
    Switch::Tap, Switch::PadNatural, Switch::Typing, Switch::MouseNatural, Switch::LeftHanded,
    Switch::Dock, Switch::Intellihide, Switch::Tint, Switch::Animations, Switch::Blur, Switch::Mute, Switch::LockOnSuspend, Switch::LockMusic, Switch::LockNotifications, Switch::Clipboard, Switch::ClipboardKeep,
    Switch::Sync, Switch::SyncSettings, Switch::SyncThemes, Switch::SyncAi, Switch::SyncKeys, Switch::SyncBookmarks, Switch::SyncHistory, Switch::SyncPasswords, Switch::WallpaperMoves,
    Switch::Wifi, Switch::Bluetooth, Switch::Tailscale, Switch::Ai,
];

/// A slider of the pages.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Slider {
    Opacity,
    Volume,
    Brightness,
    /// The space between tiled windows.
    Gap,
    /// `style.text_scale`.
    TextSize,
    PadSpeed,
    MouseSpeed,
    /// How long before a held key repeats, and how fast.
    Delay,
    Rate,
}

/// What a select's open menu chooses.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuKind {
    Language,
    WindowMenu,
    /// A screen's scale, resolution or rate.
    Screen(ScreenHit),
    /// When the session locks, when the screens go off.
    Number(Number),
    /// The keyboard's layout, or the second one.
    KeyLayout(bool),
    /// The app of a kind of file (`lite_core::open::KINDS`).
    DefaultApp(usize),
}

/// What a point of the window does when clicked.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    /// A page of the strip.
    Nav(Group),
    /// A category from a tile of the Overview.
    Open(Cat),
    /// A setting of a category, by its key.
    Section(Cat, &'static str),
    /// A chip under the title.
    Part(usize),
    /// Where the sound goes.
    Output(usize),
    Result(usize),
    Search,
    SearchClear,
    /// Back from a tool server to the list.
    Back,
    Ts(TsHit),
    Ai(AiHit),
    Vc(VHit),
    Sync(SyncHit),
    Screen(ScreenHit),
    Number(Number),
    KeyLayout(bool),
    DefaultApp(usize),
    /// A picture of the user's as the wallpaper.
    Picture,
    /// Where the weather is asked for.
    Place,
    /// A dialog's cancel and OK buttons.
    DialogCancel,
    DialogOk,
    /// A row of an open select's menu.
    Item(usize),
    /// A theme of the list.
    Theme(usize),
    ThemeEditor,
    ContentColor(usize),
    Slider(Slider),
    Toggle(Switch),
    Size(usize),
    Wallpaper(usize),
    /// An icon set (`icon::SETS`).
    IconSet(usize),
    Pin(usize),
    WidgetsEdit,
    WidgetsAdd,
    SoundDevices,
    Wifi,
    Bluetooth,
    LanguageSelect,
    /// Windows or tiling.
    Layout(usize),
    WindowMenuSelect,
    UpdatesCheck,
    Store,
    Tools(ToolHit),
}

/// The languages Lite's catalogs come in, with their own names.
pub const LANGUAGES: [(&str, &str); 26] = [
    ("bg", "Български"),
    ("cs", "Čeština"),
    ("da", "Dansk"),
    ("de", "Deutsch"),
    ("el", "Ελληνικά"),
    ("en", "English"),
    ("es", "Español"),
    ("et", "Eesti"),
    ("fi", "Suomi"),
    ("fr", "Français"),
    ("ga", "Gaeilge"),
    ("hr", "Hrvatski"),
    ("hu", "Magyar"),
    ("it", "Italiano"),
    ("lt", "Lietuvių"),
    ("lv", "Latviešu"),
    ("mt", "Malti"),
    ("nl", "Nederlands"),
    ("pl", "Polski"),
    ("pt", "Português"),
    ("ro", "Română"),
    ("ru", "Русский"),
    ("sk", "Slovenčina"),
    ("sl", "Slovenščina"),
    ("sv", "Svenska"),
    ("uk", "Українська"),
];

/// The machine's readings a page shows, taken when it comes on screen.
#[derive(Default)]
pub struct Readings {
    pub backlight: Option<lite_core::system::Backlight>,
    pub brightness: f32,
    pub volume: Option<(f32, bool)>,
    /// The Wi-Fi network in use.
    pub wifi: Option<String>,
    /// About: label and value rows, read once.
    pub about: Vec<(&'static str, String)>,
    pub themes: Vec<theme::ThemeInfo>,
    /// Their colors, for the small windows.
    pub swatches: Vec<Option<home::Swatch>>,
    /// The weather's place, as the user wrote it.
    pub place: String,
}

pub struct View {
    pub text: Text,
    pub cat: Cat,
    /// The chip of the part looked at.
    part: usize,
    pub search: TextField,
    results: Vec<Found>,
    /// The fixed parts' hits (headers, search, overlays).
    hits: Vec<(R, Hit)>,
    top: Top<Hit>,
    /// The search's results: their
    /// hits, their area and how far they are scrolled.
    list_hits: Vec<(R, Hit)>,
    list_area: R,
    list_scroll: Scroll,
    /// What the search says when it finds nothing.
    nothing: Empty,
    title: PageTitle,
    /// The next row is under its card's title.
    pub titled: bool,
    /// The page's hits (kept when a repaint does not reach the page).
    pub body_hits: Vec<(R, Hit)>,
    pub body: R,
    pub scroll: Scroll,
    /// Where each setting's title was drawn: key, content y, height.
    pub marks: Vec<(&'static str, f32, f32)>,
    /// A setting to bring into view after the next paint.
    reveal: Option<&'static str>,
    /// ... at the top of the page, as a chip does.
    reveal_top: bool,
    /// The setting found last and when, marked for a moment.
    pub found: Option<(&'static str, Instant)>,
    /// Whether the top was a bar when it was painted last.
    was_barred: bool,
    /// Paint again once more (after a reveal scrolled).
    again: bool,
    pub lines: Vec<(usize, usize)>,
    pub fx: Fades<Hit>,
    /// Switch positions, sliding between off (0) and on (1).
    pub switches: [Anim; SWITCHES.len()],
    pub settings: Settings,
    pub apps: Vec<DesktopApp>,
    /// What is read off this thread.
    pub machine: Machine,
    /// The wallpapers in the sizes on screen: which, width, height.
    pub small: Vec<((usize, u32, u32), Pixmap)>,
    small_gen: u64,
    pub backs: Option<Backdrops>,
    pub head: Head,
    pub host: String,
    /// How many updates the last check found.
    pub updates: usize,
    /// The assistant: on, its model and whose it is.
    pub ai_on: bool,
    pub ai_now: (String, String),
    /// Each icon set's preview glyphs, and the theme generation they were drawn for.
    pub previews: Vec<Vec<Option<Pixmap>>>,
    pub previews_gen: u64,
    /// The sliders' tracks (x0, x1) and the one being dragged with its value.
    pub tracks: [(f32, f32); 10],
    pub drag: Option<(Slider, f32)>,
    /// An open select: its menu, what it chooses, the values of its rows.
    pub menu: Option<(Menu, MenuKind, Vec<String>)>,
    pub rd: Readings,
    /// The window's size (dialogs center on it).
    pub win: (f32, f32),
    pub compact: bool,
    pub ts: tailscale::Page,
    pub ai: assistant::Page,
    pub vc: voice::Page,
    pub vc_summary: String,
    pub disp: display::Page,
    pub input: input::Page,
    pub sync: sync::Page,
    pub defaults: defaults::Page,
    pub tools: tools::Page,
    /// Choosing a picture for the wallpaper.
    pub chooser: Option<FileChooser>,
    /// The picture kept from before, and whether the wallpaper in use can move.
    pub kept: Option<usize>,
    pub film: bool,
    /// Asking for the weather's place.
    pub place: Option<Prompt>,
}

/// Writes one key into the user's theme; every running app follows.
pub fn set_theme_key(key: &str, v: Value) {
    let t = theme::current();
    let mut values = t.user_values().clone();
    values.insert(key.to_string(), v);
    if let Err(e) = theme::write_user(&t.base, &values) {
        eprintln!("lite-settings: {}: {e}", theme::user_file().display());
    }
}

/// Makes theme `id` the base of the user's theme, keeping the user's own keys
/// (icons, glass), as lite-theme's list does.
fn set_theme_base(id: &str) {
    let t = theme::current();
    if let Err(e) = theme::write_user(id, t.user_values()) {
        eprintln!("lite-settings: {}: {e}", theme::user_file().display());
    }
}

impl View {
    /// The search is open: a field in the top.
    fn searching(&self) -> bool {
        self.search.focused || !self.search.is_empty()
    }

    /// The page shows, not the search's results.
    fn page_on(&self) -> bool {
        self.search.is_empty()
    }

    /// Whether `cat` is on the page.
    fn on(&self, cat: Cat) -> bool {
        self.cat.page().contains(&cat)
    }

    /// Whether the page is under the top.
    fn barred(&self) -> bool {
        // A page's title is right under the top; the Overview's head leaves more room.
        let off = self.scroll.offset();
        self.page_on() && if self.cat == Cat::Home { top::scrolled(off) } else { off > 6.0 }
    }

    /// The page's name: a tool server's own on its page.
    fn page_title(&self) -> String {
        self.tools.title().filter(|_| self.cat == Cat::Tools).unwrap_or(self.cat.group().title()).to_string()
    }

    /// What the window puts in its top.
    fn fill<'a>(&self, pages: &'a [(Hit, &'static str, &'static str)], w: f32) -> Fill<'a, Hit> {
        let back = self.cat == Cat::Tools && self.tools.title().is_some();
        Fill {
            pages,
            page: GROUPS.iter().position(|g| *g == self.cat.group()).unwrap_or(0),
            back: back.then(|| (Hit::Back, i18n::t("common.back"))),
            search: Some((Hit::Search, i18n::t("common.search"))),
            // The field is there where there is room for it.
            searching: self.searching() || w > 900.0,
            ..Fill::default()
        }
    }

    fn paint(&mut self, cv: &mut Canvas) {
        self.hits.clear();
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        self.win = (w, h);
        self.compact = w <= chrome::NARROW;
        if self.small_gen != theme::generation() {
            (self.small_gen, _) = (theme::generation(), self.small.clear());
        }
        lite_ui::glass::fill_window(cv, c("palette.panel"));
        if self.search.is_empty() {
            self.paint_page(cv, w, h);
        } else {
            self.paint_results(cv, (0.0, 0.0, w, h));
        }
        if self.cat != Cat::Home || !self.search.is_empty() {
            // The window's colour is the wallpaper's on every page, the one chosen now too.
            self.head_picture(w, cv.scale());
        }
        self.paint_top(cv, w);
        self.paint_overlays(cv, w, h);
        if let Some(fc) = self.chooser.as_mut() {
            fc.paint(cv, &mut self.text);
        }
    }

    fn paint_top(&mut self, cv: &mut Canvas, w: f32) {
        let pages = GROUPS.map(|g| (Hit::Nav(g), g.title(), g.icon()));
        let fill = self.fill(&pages, w);
        self.top.layout(&self.text, w, &fill);
        self.hits.extend(self.top.hits().filter_map(|(r, h)| Some((r, h?))));
        let barred = self.barred();
        self.was_barred = barred;
        let title = if barred && fill.back.is_some() { self.page_title() } else { String::new() };
        let fx = &self.fx;
        self.top.paint(cv, &mut self.text, &fill, Some(Mini { picture: None, title: &title }), barred, |h| fx.get(h), 0.0);
        if let Some(r) = self.top.field {
            let parts = field::search_bar(cv, &mut self.text, r, &self.search, i18n::t("common.search"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
            self.hits.extend(parts.clear.map(|c| (c, Hit::SearchClear)));
            self.hits.push((r, Hit::Search));
        }
    }

    /// What the search found, in the place of the page.
    fn paint_results(&mut self, cv: &mut Canvas, r: R) {
        if self.results.is_empty() {
            self.list_hits.clear();
            self.list_area = r;
            return self.nothing.paint_in(cv, &mut self.text, r, "ui/search", i18n::t("chat.toolCard.noResults"), "");
        }
        self.paint_rows(cv, r, i18n::t("plugins.searchResults"), self.results.len(), |v, i| {
            let (cat, title, small) = match v.results[i] {
                Found::Cat(cat) => (cat, cat.title(), cat.desc()),
                Found::Setting(k) => (INDEX[k].cat, i18n::t(INDEX[k].key), INDEX[k].cat.title()),
            };
            (Hit::Result(i), cat, title, small.to_string())
        });
    }

    /// A page of `n` rows that lead somewhere, under a title: a category's icon, a name and
    /// a line under it.
    fn paint_rows(&mut self, cv: &mut Canvas, r: R, title: &str, n: usize, row: impl Fn(&View, usize) -> (Hit, Cat, &'static str, String)) {
        let pad = parts::page_pad(self.win.0);
        let area = (r.0, r.1 + top::H, r.2, r.3 - top::H);
        self.list_area = area;
        let (x, w) = (r.0 + pad - parts::ROW_PAD, (r.2 - 2.0 * pad).min(COLUMN) + 2.0 * parts::ROW_PAD);
        const TOP: f32 = 16.0;
        self.title.layout(&self.text, (r.0 + pad, TOP, w - 2.0 * parts::ROW_PAD), TITLE, title, "", 0);
        let head = (TOP + self.title.h + TITLE_GAP - 8.0).round();
        self.list_scroll.pane(cv, area);
        self.list_scroll.layout(head + n as f32 * parts::ROW_TWO + PAGE_FOOT, area.3);
        let top = area.1 - self.list_scroll.offset();
        clipped(cv, area, |cv| {
            self.list_hits.clear();
            self.title.paint(cv, &mut self.text, top);
            for i in 0..n {
                let rr = (x, top + head + i as f32 * parts::ROW_TWO, w, parts::ROW_TWO);
                let (hit, cat, name, small) = row(self, i);
                self.list_hits.push((rr, hit));
                if !cv.visible(rr.0, rr.1, rr.2, rr.3) {
                    continue;
                }
                data::row_hover(cv, rr, self.fx.get(hit));
                icon::draw(cv, cat.icon(), rr.0 + data::NAV_ICON_X, rr.1 + rr.3 / 2.0, data::NAV_ICON, fg());
                parts::row_text(cv, &mut self.text, rr, rr.0 + data::NAV_LABEL_X, rr.2 - data::NAV_LABEL_X - 34.0, name, &small, false);
                icons::chevron_right(cv, rr.0 + rr.2 - 20.0, rr.1 + rr.3 / 2.0, 16.0, dim());
            }
        });
        self.list_scroll.paint_bar(cv, area);
    }

    /// The page: the Overview, or its title, its chips and its cards.
    fn paint_page(&mut self, cv: &mut Canvas, w: f32, h: f32) {
        let pad = parts::page_pad(w);
        let body = (0.0, 0.0, w, h);
        self.body = body;
        self.scroll.pane(cv, body);
        let start = -self.scroll.offset();
        let mut height = None;
        clipped(cv, body, |cv| {
            self.body_hits.clear();
            self.marks.clear();
            self.titled = false;
            let end = if self.cat == Cat::Home {
                self.paint_home(cv, w, start)
            } else {
                head::tone_down(cv, (0.0, start, w, 330.0));
                self.title.layout(&self.text, (pad, TITLE_TOP, w - 2.0 * pad), TITLE, &self.page_title(), "", 0);
                self.title.paint(cv, &mut self.text, start);
                let y = self.paint_parts(cv, pad, w - 2.0 * pad, start + TITLE_TOP + self.title.h + TITLE_GAP);
                let mut cols = Cols::new(pad, w - 2.0 * pad, y.round());
                for cat in self.cat.page() {
                    self.paint_cat(cv, *cat, &mut cols);
                }
                cols.end()
            };
            height = Some(end - start);
        });
        if let Some(hgt) = height {
            let was = self.scroll.offset();
            self.scroll.layout(hgt + PAGE_FOOT, body.3);
            if self.scroll.offset() != was {
                // The window grew or the page shrank: painted too far down.
                self.again = true;
            }
            if let Some(key) = self.reveal.take() {
                match self.marks.iter().find(|m| m.0 == key) {
                    Some(&(_, y, h)) => {
                        let above = if std::mem::take(&mut self.reveal_top) { top::H + layout::HEADING_H + 14.0 } else { (body.3 - h) / 3.0 };
                        self.scroll.jump(y - above);
                        self.found = Some((key, Instant::now()));
                    }
                    // Its settings are still being read.
                    None if (self.cat == Cat::Assistant && self.ai.snap.is_none()) || (self.cat == Cat::Tools && self.tools.loading()) => {
                        self.reveal = Some(key);
                        return self.paint_bar(cv, body);
                    }
                    None => self.scroll.jump(0.0),
                }
                self.again = true;
            }
        }
        self.paint_bar(cv, body);
    }

    fn paint_bar(&mut self, cv: &mut Canvas, body: R) {
        let y = if self.barred() { top::H } else { 0.0 };
        self.scroll.paint_bar(cv, (0.0, y, body.2 - 4.0, body.3 - y));
    }

    /// The chips of the page's parts from `y`; returns where the cards start.
    fn paint_parts(&mut self, cv: &mut Canvas, x: f32, w: f32, y: f32) -> f32 {
        let all = self.cat.group().sections();
        let mut rects = Vec::with_capacity(all.len());
        let widths: Vec<f32> = all.iter().map(|s| data::chip_width(&self.text, i18n::t(s.name), false, false)).collect();
        let end = data::flow(widths, x, y, w, data::CHIP_H, 6.0, &mut rects);
        for (i, (r, s)) in rects.into_iter().zip(all).enumerate() {
            data::chip(cv, &mut self.text, r, i18n::t(s.name), None, i == self.part, self.fx.get(Hit::Part(i)), None);
            self.body_hits.push((r, Hit::Part(i)));
        }
        end + CHIPS_GAP
    }

    /// The cards of a category.
    fn paint_cat(&mut self, cv: &mut Canvas, cat: Cat, cols: &mut Cols) {
        match cat {
            Cat::Home => {}
            Cat::Appearance => self.paint_appearance(cv, cols),
            Cat::Desktop => self.paint_desktop(cv, cols),
            Cat::Display => self.paint_display(cv, cols),
            Cat::Sound => self.paint_sound(cv, cols),
            Cat::Input => {
                let (x, w, y) = cols.at(1);
                let y = self.paint_input(cv, x, w, y);
                cols.next(1, y);
            }
            Cat::Keyboard => {
                let (x, w, y) = cols.at(1);
                let y = self.paint_keyboard(cv, x, w, y);
                cols.next(1, y);
            }
            Cat::Network => self.paint_network(cv, cols),
            Cat::Sync => self.paint_sync(cv, cols),
            Cat::Apps => self.paint_defaults(cv, cols),
            Cat::Tools => self.paint_tools(cv, cols),
            Cat::Language => self.paint_language(cv, cols),
            Cat::Updates => self.paint_updates(cv, cols),
            Cat::About => self.paint_about(cv, cols),
            Cat::Assistant => {
                let fx = &self.fx;
                let mut hits = Vec::new();
                let mut marks = Vec::new();
                self.ai.paint(cv, &mut self.text, cols, self.compact, &|h| fx.get(Hit::Ai(h)), &mut hits, &mut marks);
                self.again |= self.ai.tiles.end();
                self.body_hits.extend(hits.into_iter().map(|(r, h)| (r, Hit::Ai(h))));
                let base = self.body.1 - self.scroll.offset();
                self.marks.extend(marks.into_iter().map(|(k, y, h)| (k, y - base, h)));
            }
            Cat::Voice => {
                let fx = &self.fx;
                let mut hits = Vec::new();
                self.vc.paint(cv, &mut self.text, cols, &|h| fx.get(Hit::Vc(h)), &mut hits);
                self.again |= self.vc.tiles.end();
                self.body_hits.extend(hits.into_iter().map(|(r, h)| (r, Hit::Vc(h))));
            }
        }
    }

    /// Toasts, open menus and dialogs, over everything.
    fn paint_overlays(&mut self, cv: &mut Canvas, w: f32, h: f32) {
        let panel = (0.0, top::H, w, h - top::H);
        for t in [&mut self.ts.toast, &mut self.ai.toast, &mut self.vc.toast, &mut self.disp.toast, &mut self.sync.toast, &mut self.defaults.toast, &mut self.tools.toast] {
            if t.shown() {
                let r = t.place(&self.text, panel.2, panel.3);
                t.rect = Some((r.0 + panel.0, r.1 + panel.1, r.2, r.3));
                t.paint(cv, &mut self.text);
            }
        }
        if let Some((m, kind, ids)) = self.menu.take() {
            match kind {
                MenuKind::DefaultApp(k) => self.paint_default_menu(cv, &m, &ids, k),
                _ => m.paint(cv, &mut self.text, |i| self.fx.get(Hit::Item(i))),
            }
            self.menu = Some((m, kind, ids));
        }
        let fx = &self.fx;
        if let Some((m, _, _)) = &self.menu {
            let rows: Vec<(R, Hit)> = (0..m.items.len()).filter_map(|i| m.row_rect(i).map(|r| (r, Hit::Item(i)))).collect();
            self.hits.splice(0..0, rows);
        }
        if self.cat == Cat::Assistant {
            self.ai.paint_menu(cv, &mut self.text, &|h| fx.get(Hit::Ai(h)));
            if let Some(rows) = self.ai.menu_rows() {
                self.hits.splice(0..0, rows.into_iter().map(|(r, i)| (r, Hit::Ai(AiHit::Item(i)))));
            }
        }
        if self.cat == Cat::Voice {
            self.vc.paint_menu(cv, &mut self.text, &|h| fx.get(Hit::Vc(h)));
            if let Some(rows) = self.vc.menu_rows() {
                self.hits.splice(0..0, rows.into_iter().map(|(r, i)| (r, Hit::Vc(VHit::Item(i)))));
            }
        }
        let hover = [self.fx.get(Hit::DialogCancel), self.fx.get(Hit::DialogOk)];
        let buttons = if let Some(b) = self.ts.dialog_buttons() {
            self.ts.paint_dialog(cv, &mut self.text, w, h, hover);
            Some(b)
        } else if let Some(b) = self.ai.dialog_buttons() {
            self.ai.paint_dialog(cv, &mut self.text, w, h, hover);
            Some(b)
        } else if let Some(b) = self.vc.dialog_buttons() {
            self.vc.paint_dialog(cv, &mut self.text, w, h, hover);
            Some(b)
        } else if let Some(b) = self.sync.dialog_buttons() {
            self.sync.paint_dialog(cv, &mut self.text, w, h, hover);
            Some(b)
        } else if self.tools.dialog.is_some() {
            self.tools.paint_dialog(cv, &mut self.text, w, h, hover);
            self.tools.dialog_buttons()
        } else if let Some(p) = self.place.as_mut() {
            p.layout(&self.text, w, h);
            p.paint(cv, &mut self.text, (0.0, 0.0, w, h), hover);
            Some([p.cancel_r, p.ok_r])
        } else if self.disp.asking() {
            self.disp.paint_dialog(cv, &mut self.text, w, h, hover);
            self.disp.dialog_buttons()
        } else {
            None
        };
        if let Some([cancel, ok]) = buttons {
            self.hits.push((cancel, Hit::DialogCancel));
            self.hits.push((ok, Hit::DialogOk));
        }
    }

    fn dialog_open(&self) -> bool {
        self.ts.dialog.is_some() || self.ai.dialog.is_some() || self.vc.dialog.is_some() || self.sync.dialog.is_some() || self.tools.dialog.is_some() || self.disp.asking() || self.place.is_some()
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if self.dialog_open() {
            // Only the dialog's buttons take the pointer while it is open.
            return self.hits.iter().find(|(r, h)| matches!(h, Hit::DialogCancel | Hit::DialogOk) && inside(*r, x, y)).map(|(_, h)| *h);
        }
        if let Some((_, h)) = self.hits.iter().find(|(r, _)| inside(*r, x, y)) {
            return Some(*h);
        }
        if !self.page_on() {
            return self.list_hits.iter().find(|(r, _)| inside(self.list_area, x, y) && inside(*r, x, y)).map(|(_, h)| *h);
        }
        // What went under the top is not there.
        if !inside(self.body, x, y) || (y < top::H && self.barred()) {
            return None;
        }
        self.body_hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    pub fn switch_on(&self, s: Switch) -> bool {
        match s {
            Switch::Dock => self.settings.dock,
            Switch::WallpaperMoves => self.settings.wallpaper_moves,
            Switch::Intellihide => self.settings.intellihide,
            Switch::Tint => theme::current().flag("icons.tint"),
            Switch::Animations => !theme::current().flag("style.reduced_motion"),
            Switch::Blur => theme::current().choice("style.blur") != "off",
            Switch::Mute => self.rd.volume.is_some_and(|v| v.1),
            Switch::LockOnSuspend => self.settings.lock_on_suspend,
            Switch::LockMusic => self.settings.lock_music,
            Switch::LockNotifications => self.settings.lock_notifications,
            Switch::Clipboard => self.settings.clipboard,
            Switch::ClipboardKeep => self.settings.clipboard_keep,
            Switch::Sync => self.sync.on,
            Switch::Wifi => self.machine.wifi.as_ref().is_some_and(|w| w.enabled),
            Switch::Bluetooth => self.machine.bt.as_ref().is_some_and(|b| b.powered),
            Switch::Tailscale => self.ts.connected(),
            Switch::Ai => self.ai_on,
            s if sync::item_of(s).is_some() => self.sync.is_on(s),
            _ => self.input.is_on(s),
        }
    }

    fn sync_switches(&mut self, animate: bool) {
        for (i, s) in SWITCHES.into_iter().enumerate() {
            let v = if self.switch_on(s) { 1.0 } else { 0.0 };
            if animate {
                self.switches[i].to(v, anim::NORMAL, Ease::OutCubic);
            } else {
                self.switches[i].set(v);
            }
        }
    }

    /// How strongly the row of `key` is marked as found now (0..1).
    pub fn found_value(&self, key: &str) -> f32 {
        match self.found {
            Some((k, at)) if k == key => {
                let t = at.elapsed().as_secs_f32() / FOUND_FOR.as_secs_f32();
                (1.0 - t).clamp(0.0, 1.0)
            }
            _ => 0.0,
        }
    }

    /// The slider value under the pointer at `x` (0..1).
    fn slider_at(&self, s: Slider, x: f32) -> f32 {
        let (a, b) = self.tracks[s as usize];
        ((x - a) / (b - a).max(1.0)).clamp(0.0, 1.0)
    }

    fn refresh_search(&mut self) {
        nav::search(self.search.text(), &mut self.results);
        self.list_scroll.jump(0.0);
    }

    fn read_themes(&mut self) {
        let now = theme::list();
        if now.iter().map(|t| &t.id).ne(self.rd.themes.iter().map(|t| &t.id)) || self.rd.swatches.len() != now.len() {
            self.rd.swatches = now.iter().map(|t| home::swatch(&t.id)).collect();
        }
        self.rd.themes = now;
    }

    /// The sound server's word is the volume's.
    fn heard(&mut self) {
        let sink = self.machine.sound.as_ref().and_then(|s| s.current(lite_sys::mixer::Target::Sink)).filter(|n| n.has_volume);
        if let (Some(n), None) = (sink, self.drag) {
            self.rd.volume = Some(((n.volume as f32 / 100.0).min(1.0), n.muted));
        }
    }

    fn read_assistant(&mut self) {
        let cfg = lite_ai::Config::load();
        (self.ai_on, self.ai_now) = (cfg.enabled, assistant::in_use(&cfg));
        self.vc_summary = voice::summary_of(&lite_voice::Config::load());
    }
}

struct SettingsApp {
    id: Option<Id>,
    v: View,
    fx_running: bool,
}

impl SettingsApp {
    /// The page, the list or the categories scrolled, or are on their way: what is there
    /// moves. The top is painted too when its bar comes or goes.
    fn mark_scrolled(&self, cx: &mut Cx<Self>, id: Id) {
        if self.v.barred() != self.v.was_barred {
            return cx.mark(id);
        }
        if self.v.page_on() {
            cx.mark_scroll(id, self.v.body, &self.v.scroll);
        } else {
            cx.mark_scroll(id, self.v.list_area, &self.v.list_scroll);
        }
    }

    /// Opens the window, or brings it forward.
    fn open(&mut self, cx: &mut Cx<Self>) {
        if self.id.is_some() {
            lite_core::sway::run_once(&format!("[app_id=\"^{APP}$\"] focus"));
            return;
        }
        let (w, h) = window_size();
        let id = cx.open_window(WindowSpec { app_id: APP, title: i18n::t("lite.settings.settings").to_string(), size: (w, h), min_size: (340, 400) });
        cx.set_window_controls(id, Some(top::CY));
        self.id = Some(id);
        self.v.settings = Settings::load();
        self.v.apps = apps::load(i18n::language());
        self.v.fx.reset();
        if self.v.backs.is_none() {
            self.v.backs = Backdrops::new().ok();
        }
        self.v.host = machine::hostname();
        self.v.updates = machine::updates();
        self.v.machine.ask(Ask::Hardware);
        self.wear(cx);
        self.shown(self.v.cat);
        self.v.sync_switches(false);
    }

    fn close(&mut self, cx: &mut Cx<Self>) {
        if let Some(id) = self.id.take() {
            cx.destroy(id);
        }
        self.hide_pages();
        self.v.menu = None;
        self.v.drag = None;
        // Opened again, it starts from the Overview; the pictures are made then.
        (self.v.cat, self.v.part) = (Cat::Home, 0);
        self.v.scroll.jump(0.0);
        self.v.backs = None;
        self.v.small.clear();
    }

    /// The window in the wallpaper's colour.
    fn wear(&self, cx: &mut Cx<Self>) {
        if let (Some(id), Some(t)) = (self.id, self.v.backs.as_ref().and_then(|b| b.tint(0))) {
            cx.set_tint(id, Some(t));
        }
    }

    fn hide_pages(&mut self) {
        for c in self.v.cat.page() {
            self.hidden(*c);
        }
    }

    /// `cat` goes off screen.
    fn hidden(&mut self, cat: Cat) {
        let v = &mut self.v;
        match cat {
            Cat::Home | Cat::Network => {
                v.ts.hidden();
                v.ts.dialog = None;
                v.disp.hidden();
            }
            Cat::Assistant => {
                v.ai.hidden();
                v.ai.dialog = None;
            }
            Cat::Voice => {
                v.vc.hidden();
                v.vc.dialog = None;
            }
            Cat::Display => v.disp.hidden(),
            Cat::Sync => v.sync.hidden(),
            Cat::Tools => v.tools.hidden(),
            _ => {}
        }
    }

    /// The page of `cat` came on screen: what it shows is read now.
    fn shown(&mut self, cat: Cat) {
        for c in cat.page() {
            self.read(*c);
        }
        self.v.sync_switches(false);
    }

    fn read(&mut self, cat: Cat) {
        let v = &mut self.v;
        match cat {
            Cat::Home => {
                v.machine.ask(Ask::Net);
                v.ts.show(None);
                v.sync.show();
                v.read_themes();
                v.read_wallpaper();
                v.read_assistant();
                self.read(Cat::Sound);
                self.read(Cat::Display);
            }
            Cat::Network => {
                v.machine.ask(Ask::Net);
                v.ts.show(None);
                v.rd.wifi = lite_core::system::wifi_quality().and_then(|(iface, _)| lite_core::system::wifi_ssid(&iface));
            }
            Cat::Assistant => v.ai.show(),
            Cat::Voice => v.vc.show(),
            Cat::Sync => v.sync.show(),
            Cat::Apps => v.defaults.show(),
            Cat::Tools => v.tools.show(),
            Cat::Sound => {
                v.machine.ask(Ask::Sound);
            }
            Cat::Display => {
                v.rd.backlight = lite_core::system::Backlight::find();
                v.rd.brightness = v.rd.backlight.as_ref().map_or(0.0, |b| b.get());
                v.disp.show();
            }
            Cat::Appearance => {
                v.read_themes();
                v.read_wallpaper();
            }
            Cat::Input | Cat::Keyboard => v.input.show(),
            Cat::Language => v.rd.place = weather_place(),
            Cat::About if v.rd.about.is_empty() => v.rd.about = pages::about_rows(),
            _ => {}
        }
    }

    /// Shows the page of `cat`, at its cards.
    fn select(&mut self, cx: &mut Cx<Self>, cat: Cat) {
        let same = self.v.on(cat);
        if !same {
            self.hide_pages();
            self.v.scroll.jump(0.0);
            self.v.fx.reset();
            self.v.menu = None;
        }
        self.v.cat = cat;
        self.shown(cat);
        let parts = cat.group().sections();
        self.v.part = parts.iter().position(|s| s.cat == cat).unwrap_or(0);
        if cat == cat.page()[0] {
            self.v.scroll.jump(0.0);
        } else if let Some(s) = parts.get(self.v.part) {
            (self.v.reveal, self.v.reveal_top) = (Some(s.mark), true);
        }
        self.v.search.set("");
        self.v.search.focused = false;
        self.mark(cx);
    }

    /// Goes to the setting `key` of `cat`.
    fn go(&mut self, cx: &mut Cx<Self>, cat: Cat, key: &'static str, to_top: bool) {
        if !self.v.on(cat) || !self.v.search.is_empty() {
            self.select(cx, cat);
        }
        self.v.cat = cat;
        (self.v.reveal, self.v.reveal_top) = (Some(key), to_top);
        if let Some(i) = cat.group().sections().iter().position(|s| s.mark == key) {
            self.v.part = i;
        }
        self.mark(cx);
    }

    /// Goes to a setting found by the search.
    fn reveal(&mut self, cx: &mut Cx<Self>, f: Found) {
        match f {
            Found::Cat(cat) => self.select(cx, cat),
            Found::Setting(i) => {
                let e = INDEX[i];
                self.go(cx, e.cat, e.key, false);
            }
        }
    }

    /// `debug …` messages drive the window for the screenshot tests (the
    /// headless compositor has no pointer): `click X Y`, `scroll DY`,
    /// `type TEXT`, `key enter|esc|backspace|tab`, `cat NAME`, `search TEXT`.
    fn debug(&mut self, cx: &mut Cx<Self>, d: &str) {
        let Some(id) = self.id else { return };
        let mut w = d.split(' ');
        let verb = w.next().unwrap_or("");
        let num = |s: Option<&str>| s.and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        match verb {
            "click" => {
                let (x, y) = (num(w.next()), num(w.next()));
                App::pointer(self, cx, id, Pointer::Motion { x, y });
                App::pointer(self, cx, id, Pointer::Press { button: BTN_LEFT, x, y });
                App::pointer(self, cx, id, Pointer::Release { button: BTN_LEFT, x, y });
            }
            "scroll" => {
                let dy = num(w.next());
                if self.v.scroll.by(dy) {
                    cx.mark(id);
                }
            }
            "type" => {
                for ch in d["type".len()..].trim_start().chars() {
                    App::key(self, cx, Key { code: 0, ch: Some(ch), letter: None, ctrl: false, shift: false, alt: false });
                }
            }
            "key" => {
                let code = match w.next() {
                    Some("enter") => keys::code::ENTER,
                    Some("esc") => keys::code::ESC,
                    Some("backspace") => keys::code::BACKSPACE,
                    Some("tab") => keys::code::TAB,
                    _ => return,
                };
                App::key(self, cx, Key { code, ch: None, letter: None, ctrl: false, shift: false, alt: false });
            }
            "cat" => {
                if let Some(c) = w.next().and_then(Cat::from_id) {
                    self.select(cx, c);
                }
            }
            "search" => {
                self.v.search.set(d["search".len()..].trim_start());
                self.v.search.focused = true;
                self.v.refresh_search();
                self.mark(cx);
            }
            _ => {}
        }
    }

    fn page_shown(&self, cat: Cat) -> bool {
        self.id.is_some() && self.v.on(cat) && self.v.page_on()
    }

    fn mark(&self, cx: &mut Cx<Self>) {
        if let Some(id) = self.id {
            cx.mark(id);
        }
    }

    /// Saves the shell settings and tells the dock and the background.
    fn save(&mut self, cx: &mut Cx<Self>) {
        self.v.settings.save();
        bus::settings_changed();
        self.mark(cx);
    }

    fn chooser_event(&mut self, cx: &mut Cx<Self>, ev: ChooserEvent) {
        let Some(id) = self.id else { return };
        match ev {
            ChooserEvent::None => return,
            ChooserEvent::Repaint(Some(r)) => return cx.mark_area(id, r),
            ChooserEvent::Repaint(None) => {}
            ChooserEvent::Cancel => self.v.chooser = None,
            ChooserEvent::Chosen(files) => {
                self.v.chooser = None;
                if let Some(f) = files.first() {
                    lite_core::wallpaper::choose(f);
                }
            }
        }
        self.v.fx.reset();
        cx.mark(id);
    }

    /// The weather's place: written where lite-sys reads it, then asked for at once.
    fn place_event(&mut self, cx: &mut Cx<Self>, ev: DialogEvent) {
        match ev {
            DialogEvent::Submit => {
                let Some(p) = self.v.place.take() else { return };
                let name = p.value().trim().to_string();
                let path = lite_core::settings::config_dir().join("weather.conf");
                let r = if name.is_empty() {
                    match std::fs::remove_file(&path) {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                        _ => Ok(()),
                    }
                } else {
                    path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, format!("place = {name}\n")))
                };
                if let Err(e) = r {
                    eprintln!("lite-settings: {}: {e}", path.display());
                }
                self.v.rd.place = name;
                // The readings kept are the other place's.
                let cache = std::env::var_os("XDG_CACHE_HOME").map(std::path::PathBuf::from).or_else(|| Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".cache")));
                if let Some(c) = cache {
                    let _ = std::fs::remove_file(c.join("lite/weather.json"));
                }
                bus::send(bus::BAR, "weather");
            }
            DialogEvent::Cancel => self.v.place = None,
            _ => {}
        }
        self.v.fx.reset();
        self.mark(cx);
    }

    fn open_menu(&mut self, kind: MenuKind) {
        let anchor = match kind {
            MenuKind::Language => self.v.body_hits.iter().find(|b| b.1 == Hit::LanguageSelect).map(|b| b.0),
            MenuKind::WindowMenu => self.v.body_hits.iter().find(|b| b.1 == Hit::WindowMenuSelect).map(|b| b.0),
            MenuKind::Screen(h) => self.v.body_hits.iter().find(|b| b.1 == Hit::Screen(h)).map(|b| b.0),
            MenuKind::KeyLayout(i) => self.v.body_hits.iter().find(|b| b.1 == Hit::KeyLayout(i)).map(|b| b.0),
            MenuKind::DefaultApp(k) => self.v.body_hits.iter().find(|b| b.1 == Hit::DefaultApp(k)).map(|b| b.0),
            MenuKind::Number(i) => self.v.body_hits.iter().find(|b| b.1 == Hit::Number(i)).map(|b| b.0),
        };
        let Some(anchor) = anchor else { return };
        let (values, labels, chosen): (Vec<String>, Vec<String>, Option<usize>) = match kind {
            MenuKind::Language => {
                let mut v = vec![String::new()];
                let mut l = vec![i18n::t("settings.system.interfaceLanguage.auto").to_string()];
                for (code, name) in LANGUAGES {
                    v.push(code.to_string());
                    l.push(name.to_string());
                }
                let cur = i18n::chosen_language().unwrap_or_default();
                let ch = v.iter().position(|c| *c == cur);
                (v, l, ch)
            }
            MenuKind::WindowMenu => {
                let v = WindowMenu::ALL.map(|m| m.id().to_string()).to_vec();
                let l = WindowMenu::ALL.map(|m| i18n::t(pages::window_menu_key(m)).to_string()).to_vec();
                (v, l, WindowMenu::ALL.iter().position(|m| *m == self.v.settings.window_menu))
            }
            MenuKind::Screen(h) => {
                let (l, ch) = self.v.disp.choices(h);
                (l.clone(), l, ch)
            }
            MenuKind::KeyLayout(second) => self.v.input.choices(second),
            MenuKind::Number(i) => i.choices(&self.v.settings),
            MenuKind::DefaultApp(k) => self.v.defaults.choices(k),
        };
        if values.is_empty() {
            return;
        }
        let menu = match kind {
            MenuKind::DefaultApp(_) => Menu::open_choices(&self.v.text, &labels, chosen, anchor, self.v.win),
            _ => Menu::open(&self.v.text, &labels, chosen, anchor, self.v.win),
        };
        self.v.menu = Some((menu, kind, values));
    }

    fn pick(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some((_, kind, values)) = self.v.menu.take() else { return };
        let Some(v) = values.get(i) else { return };
        match kind {
            MenuKind::WindowMenu => {
                self.v.settings.window_menu = WindowMenu::ALL.get(i).copied().unwrap_or_default();
                self.v.settings.save();
                bus::settings_changed();
            }
            MenuKind::Screen(h) => self.v.disp.choose(h, i),
            MenuKind::DefaultApp(k) => self.v.defaults.choose(k, v),
            MenuKind::KeyLayout(second) => self.v.input.choose(second, v),
            MenuKind::Number(i) => {
                if let Ok(m) = v.parse() {
                    *i.of(&mut self.v.settings) = m;
                    self.save(cx);
                }
            }
            MenuKind::Language => {
                let path = i18n::language_file();
                let r = if v.is_empty() {
                    match std::fs::remove_file(&path) {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                        _ => Ok(()),
                    }
                } else {
                    path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, format!("{v}\n")))
                };
                if let Err(e) = r {
                    eprintln!("lite-settings: {}: {e}", path.display());
                }
            }
        }
    }

    fn press(&mut self, cx: &mut Cx<Self>, id: Id, x: f32, y: f32) {
        if self.v.ts.dialog.is_some() {
            self.v.ts.dialog_press(&self.v.text, x, y);
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.ai.dialog.is_some() {
            self.v.ai.dialog_press(&self.v.text, x, y);
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.vc.dialog.is_some() {
            self.v.vc.dialog_press(x, y);
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.sync.dialog.is_some() {
            self.v.sync.dialog_press(&self.v.text, x, y);
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.tools.dialog.is_some() {
            self.v.tools.dialog_press(&self.v.text, x, y, self.v.win);
            self.v.fx.reset();
            return self.mark(cx);
        }
        if let Some(p) = self.v.place.as_mut() {
            let e = p.press(&self.v.text, x, y);
            return self.place_event(cx, e);
        }
        if let Some([cancel, ok]) = self.v.disp.dialog_buttons() {
            if inside(ok, x, y) {
                self.v.disp.keep();
            } else if inside(cancel, x, y) {
                self.v.disp.revert();
            }
            self.v.fx.reset();
            return self.mark(cx);
        }
        let hit = self.v.hit_at(x, y);
        // A press beside an open menu closes it, and only that.
        if self.v.menu.is_some() && !matches!(hit, Some(Hit::Item(_))) {
            self.v.menu = None;
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.ai.menu_open() && !matches!(hit, Some(Hit::Ai(AiHit::Item(_)))) {
            self.v.ai.close_menu();
            self.v.fx.reset();
            return self.mark(cx);
        }
        if self.v.vc.menu_open() && !matches!(hit, Some(Hit::Vc(VHit::Item(_)))) {
            self.v.vc.close_menu();
            self.v.fx.reset();
            return self.mark(cx);
        }
        if !matches!(hit, Some(Hit::Ai(_))) && self.v.ai.click_elsewhere() {
            self.mark(cx);
        }
        if !matches!(hit, Some(Hit::Vc(_))) && self.v.vc.click_elsewhere() {
            self.mark(cx);
        }
        if !matches!(hit, Some(Hit::Search | Hit::SearchClear)) && self.v.search.focused {
            self.v.search.focused = false;
            self.mark(cx);
        }
        let s = &mut self.v.settings;
        match hit {
            None => {
                // The top stands for a title bar: dragging it moves the window.
                if y < top::H {
                    cx.begin_move(id);
                }
                return;
            }
            Some(Hit::Search) => {
                self.v.search.focused = true;
                return self.mark(cx);
            }
            Some(Hit::SearchClear) => {
                self.v.search.set("");
                self.v.search.focused = true;
                self.v.refresh_search();
                return self.mark(cx);
            }
            Some(Hit::Nav(g)) => return self.select(cx, g.first()),
            Some(Hit::Open(cat)) => return self.select(cx, cat),
            Some(Hit::Section(cat, key)) => return self.go(cx, cat, key, true),
            Some(Hit::Part(i)) => {
                let s = &self.v.cat.group().sections()[i];
                return self.go(cx, s.cat, s.mark, true);
            }
            Some(Hit::Output(i)) => {
                if let Some(sound) = self.v.machine.sound.as_mut() {
                    let Some(id) = sound.sinks.get(i).map(|n| n.id.clone()) else { return };
                    sound.sinks.iter_mut().enumerate().for_each(|(k, n)| n.default = k == i);
                    self.v.machine.ask(Ask::Output(id));
                }
                return self.mark(cx);
            }
            Some(Hit::Result(i)) => {
                if let Some(f) = self.v.results.get(i).copied() {
                    self.reveal(cx, f);
                }
                return;
            }
            Some(Hit::Back) if !self.v.search.is_empty() => {
                self.v.search.set("");
                self.v.refresh_search();
                return self.mark(cx);
            }
            Some(Hit::Back) if self.v.cat == Cat::Tools => {
                if !self.v.tools.back() {
                    return self.select(cx, Cat::Assistant);
                }
                self.v.scroll.jump(0.0);
                self.v.fx.reset();
                return self.mark(cx);
            }
            Some(Hit::Back) => return,
            Some(Hit::Item(i)) => {
                self.pick(cx, i);
                return self.mark(cx);
            }
            Some(Hit::Vc(h)) => {
                if self.v.vc.click(h, &self.v.text, x, self.v.win) {
                    self.v.fx.reset();
                    self.mark(cx);
                }
                return;
            }
            Some(Hit::Ai(h)) => {
                if self.v.ai.click(h, &self.v.text, x, self.v.win) {
                    self.v.fx.reset();
                    self.mark(cx);
                }
                return;
            }
            Some(Hit::Ts(h)) => {
                match self.v.ts.click(h, &self.v.text, self.v.win) {
                    TsEffect::Close => self.close(cx),
                    TsEffect::Repaint => self.mark(cx),
                    TsEffect::None => {}
                }
                return;
            }
            Some(Hit::Screen(h)) => {
                match h {
                    ScreenHit::Map => {
                        self.v.disp.map.press(x, y);
                    }
                    ScreenHit::On(i) => self.v.disp.toggle(i),
                    h => self.open_menu(MenuKind::Screen(h)),
                }
                return self.mark(cx);
            }
            Some(Hit::KeyLayout(second)) => {
                self.open_menu(MenuKind::KeyLayout(second));
                return self.mark(cx);
            }
            Some(Hit::Picture) => {
                let mut fc = FileChooser::open(Options::open(false).title(i18n::t("settings.appearance.background.chooseImage")).filter(Filter::images()));
                fc.layout(&self.v.text, self.v.win.0, self.v.win.1);
                self.v.chooser = Some(fc);
                return self.mark(cx);
            }
            Some(Hit::Place) => {
                let msg = format!("{}\n{}", i18n::t("lite.settings.weather_place"), i18n::t("lite.settings.weather_place.desc"));
                self.v.place = Some(Prompt::new(msg, &self.v.rd.place, i18n::t("common.ok"), i18n::t("common.cancel")));
                return self.mark(cx);
            }
            Some(Hit::DefaultApp(k)) => {
                self.open_menu(MenuKind::DefaultApp(k));
                return self.mark(cx);
            }
            Some(Hit::Number(i)) => {
                self.open_menu(MenuKind::Number(i));
                return self.mark(cx);
            }
            Some(Hit::DialogCancel | Hit::DialogOk) => return,
            Some(Hit::Tools(h)) => {
                self.v.tools.click(h, &self.v.text, self.v.win);
                if matches!(h, ToolHit::Open(_)) {
                    self.v.scroll.jump(0.0);
                }
                self.v.fx.reset();
                return self.mark(cx);
            }
            Some(Hit::Theme(i)) => {
                if let Some(t) = self.v.rd.themes.get(i) {
                    set_theme_base(&t.id);
                }
                return;
            }
            Some(Hit::LanguageSelect) => {
                self.open_menu(MenuKind::Language);
                return self.mark(cx);
            }
            Some(Hit::WindowMenuSelect) => {
                self.open_menu(MenuKind::WindowMenu);
                return self.mark(cx);
            }
            Some(Hit::ThemeEditor) => return bus::send_or_start(bus::THEME, "open"),
            Some(Hit::WidgetsEdit) => return bus::send_or_start(bus::WIDGETS, "edit"),
            Some(Hit::WidgetsAdd) => return bus::send_or_start(bus::WIDGETS, "add"),
            Some(Hit::SoundDevices) => return bus::send_or_start(bus::QUICK, "open sound"),
            Some(Hit::Wifi) => return bus::send_or_start(bus::QUICK, "open network"),
            Some(Hit::Bluetooth) => return bus::send_or_start(bus::QUICK, "open bluetooth"),
            Some(Hit::UpdatesCheck) => return bus::send_or_start("lite-store", "updates"),
            Some(Hit::Store) => return bus::send_or_start("lite-store", "open"),
            Some(Hit::ContentColor(i)) => return set_theme_key("style.content_color", Value::String(lite_ui::tint::STRENGTHS[lite_ui::tint::STRENGTHS.len() - 1 - i].into())),
            Some(Hit::IconSet(i)) => return set_theme_key("icons.set", Value::String(icon::SETS[i].to_string())),
            Some(Hit::Slider(sl)) => {
                let v = self.v.slider_at(sl, x);
                self.slide(cx, sl, v);
                return;
            }
            Some(Hit::Toggle(Switch::Tint)) => return set_theme_key("icons.tint", Value::Bool(!theme::current().flag("icons.tint"))),
            Some(Hit::Toggle(Switch::Blur)) => {
                let on = self.v.switch_on(Switch::Blur);
                return set_theme_key("style.blur", Value::String(if on { "off" } else { "auto" }.into()));
            }
            Some(Hit::Toggle(Switch::Animations)) => return set_theme_key("style.reduced_motion", Value::Bool(!theme::current().flag("style.reduced_motion"))),
            Some(Hit::Toggle(Switch::Wifi)) => {
                let Some(w) = self.v.machine.wifi.as_mut() else { return };
                w.enabled = !w.enabled;
                let on = w.enabled;
                self.v.machine.ask(Ask::Wifi(on));
                self.v.sync_switches(true);
                return self.mark(cx);
            }
            Some(Hit::Toggle(Switch::Bluetooth)) => {
                let Some(b) = self.v.machine.bt.as_mut() else { return };
                b.powered = !b.powered;
                let on = b.powered;
                self.v.machine.ask(Ask::Bluetooth(on));
                self.v.sync_switches(true);
                return self.mark(cx);
            }
            Some(Hit::Toggle(Switch::Tailscale)) => {
                let h = if self.v.ts.connected() { TsHit::Disconnect } else { TsHit::SignIn };
                self.v.ts.click(h, &self.v.text, self.v.win);
                return self.mark(cx);
            }
            Some(Hit::Toggle(Switch::Ai)) => {
                assistant::set_enabled(!self.v.ai_on);
                self.v.read_assistant();
                self.v.sync_switches(true);
                return self.mark(cx);
            }
            Some(Hit::Toggle(Switch::Mute)) => {
                let Some((_, muted)) = self.v.rd.volume.as_mut() else { return };
                *muted = !*muted;
                let on = *muted;
                self.v.machine.ask(Ask::Mute(on));
                self.v.machine.heard((self.v.rd.volume.map_or(0.0, |v| v.0) * 100.0).round() as u32, on);
                self.v.sync_switches(true);
                return self.mark(cx);
            }
            Some(Hit::Toggle(sw @ (Switch::Tap | Switch::PadNatural | Switch::Typing | Switch::MouseNatural | Switch::LeftHanded))) => {
                self.v.input.toggle(sw);
                self.v.sync_switches(true);
                return self.mark(cx);
            }
            Some(Hit::Toggle(sw @ (Switch::Sync | Switch::SyncSettings | Switch::SyncThemes | Switch::SyncAi | Switch::SyncKeys | Switch::SyncBookmarks | Switch::SyncHistory | Switch::SyncPasswords))) => {
                self.v.sync.toggle(sw);
                self.v.sync_switches(true);
                return self.mark(cx);
            }
            Some(Hit::Sync(h)) => {
                self.v.sync.click(h, &self.v.text, self.v.win);
                return self.mark(cx);
            }
            Some(Hit::Toggle(Switch::Dock)) => s.dock = !s.dock,
            Some(Hit::Toggle(Switch::WallpaperMoves)) => s.wallpaper_moves = !s.wallpaper_moves,
            Some(Hit::Toggle(Switch::Intellihide)) => s.intellihide = !s.intellihide,
            Some(Hit::Toggle(Switch::LockOnSuspend)) => s.lock_on_suspend = !s.lock_on_suspend,
            Some(Hit::Toggle(Switch::LockMusic)) => s.lock_music = !s.lock_music,
            Some(Hit::Toggle(Switch::LockNotifications)) => s.lock_notifications = !s.lock_notifications,
            Some(Hit::Toggle(Switch::Clipboard)) => s.clipboard = !s.clipboard,
            Some(Hit::Toggle(Switch::ClipboardKeep)) => s.clipboard_keep = !s.clipboard_keep,
            Some(Hit::Size(i)) => s.dock_size = i,
            Some(Hit::Layout(i)) => s.tiling = i == 1,
            Some(Hit::Wallpaper(i)) => s.wallpaper = i,
            Some(Hit::Pin(i)) => {
                let id = self.v.apps[i].id.clone();
                s.toggle_pin(&id);
            }
        }
        self.v.read_wallpaper();
        self.v.sync_switches(true);
        self.save(cx);
    }

    /// A slider pressed or dragged to `v`.
    fn slide(&mut self, cx: &mut Cx<Self>, s: Slider, v: f32) {
        self.v.drag = Some((s, v));
        // Brightness follows the pointer (a sysfs write).
        if s == Slider::Brightness {
            if let Some(b) = &self.v.rd.backlight {
                b.set(v.max(0.02));
                self.v.rd.brightness = v.max(0.02);
            }
        }
        self.mark(cx);
    }

    /// The slider let go: written once (not once per move).
    fn slide_end(&mut self, cx: &mut Cx<Self>) {
        let Some((s, v)) = self.v.drag.take() else { return };
        match s {
            Slider::Opacity => set_theme_key("style.window_opacity", Value::from(((0.5 + v * 0.5) * 20.0).round() / 20.0)),
            Slider::Volume => {
                self.v.machine.ask(Ask::Volume((v * 100.0).round() as u32));
                self.v.machine.heard((v * 100.0).round() as u32, false);
                // Moving it takes the silence away, as the menu of the bar does.
                self.v.rd.volume = Some((v, false));
                self.v.sync_switches(true);
            }
            Slider::Gap => {
                self.v.settings.gap = Some(pages::gap_at(v));
                self.save(cx);
            }
            Slider::TextSize => set_theme_key("style.text_scale", Value::from((pages::text_size_at(v) as f64 * 100.0).round() / 100.0)),
            Slider::Brightness => {}
            Slider::PadSpeed | Slider::MouseSpeed | Slider::Delay | Slider::Rate => self.v.input.slide(s, v),
        }
        self.mark(cx);
    }
}

/// The place in `weather.conf` (lite-sys `weather` reads the file).
fn weather_place() -> String {
    let text = std::fs::read_to_string(lite_core::settings::config_dir().join("weather.conf")).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == "place").map(|(_, v)| v.trim().to_string()).unwrap_or_default()
}

/// The window's first size: most of the focused screen, at most 1000 x 680.
fn window_size() -> (u32, u32) {
    let out = lite_core::sway::outputs_now();
    let o = out.iter().find(|o| o.focused).or(out.first());
    let (sw, sh) = o.map_or((1024.0, 600.0), |o| (o.width as f32 / o.scale.max(1.0), o.height as f32 / o.scale.max(1.0)));
    (((sw - 80.0).clamp(340.0, 1000.0)) as u32, ((sh - 110.0).clamp(400.0, 680.0)) as u32)
}

impl App for SettingsApp {
    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.v.hits);
        if !self.v.dialog_open() {
            let (area, hits) = if self.v.page_on() { (self.v.body, &self.v.body_hits) } else { (self.v.list_area, &self.v.list_hits) };
            out.hits_in(area, lite_ui::access::Role::Item, hits);
        }
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.v.paint(cv);
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if self.v.win.0 != w as f32 {
            self.v.menu = None;
            self.v.ai.close_menu();
            self.v.vc.close_menu();
        }
        if let Some(fc) = self.v.chooser.as_mut() {
            fc.layout(&self.v.text, w as f32, h as f32);
        }
        cx.mark(id);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        // The process stays (the session started it): the next open is instant.
        self.close(cx);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if self.id != Some(id) {
            return;
        }
        if let Some(fc) = self.v.chooser.as_mut() {
            let e = fc.pointer(&self.v.text, ev, cx.modifiers());
            return self.chooser_event(cx, e);
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if let Some((s, _)) = self.v.drag {
                    let v = self.v.slider_at(s, x);
                    self.slide(cx, s, v);
                    return;
                }
                if self.v.disp.map.holding() {
                    if self.v.disp.map.drag(x, y) {
                        cx.mark(id);
                    }
                    return;
                }
                let h = self.v.hit_at(x, y);
                if !self.v.fx.hover(h).is_empty() {
                    cx.mark(id);
                }
            }
            Pointer::Release { button: BTN_LEFT, .. } => {
                if self.v.disp.map.holding() {
                    if let Some(desks) = self.v.disp.map.release() {
                        self.v.disp.arranged(&desks);
                    }
                    return cx.mark(id);
                }
                self.slide_end(cx)
            }
            Pointer::Leave => {
                if !self.v.fx.hover(None).is_empty() {
                    cx.mark(id);
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => self.press(cx, id, x, y),
            Pointer::Scroll { dy } => {
                if self.v.tools.dialog_scroll(dy) {
                    return cx.mark(id);
                }
                if let Some((m, _, _)) = self.v.menu.as_mut() {
                    if m.scroll(dy) {
                        cx.mark(id);
                    }
                    return;
                }
                if self.v.ai.menu_open() {
                    if self.v.ai.scroll_menu(dy) {
                        cx.mark(id);
                    }
                    return;
                }
                if self.v.vc.menu_open() {
                    if self.v.vc.scroll_menu(dy) {
                        cx.mark(id);
                    }
                    return;
                }
                let moved = if self.v.page_on() { self.v.scroll.by(dy) } else { self.v.list_scroll.by(dy) };
                if moved {
                    self.mark_scrolled(cx, id);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if let Some(fc) = self.v.chooser.as_mut() {
            let e = fc.key(k);
            return self.chooser_event(cx, e);
        }
        if let Some(p) = self.v.place.as_mut() {
            let e = p.key(k);
            return self.place_event(cx, e);
        }
        if self.v.menu.is_some() && k.code == keys::code::ESC {
            self.v.menu = None;
            return self.mark(cx);
        }
        if self.v.disp.asking() {
            match k.code {
                keys::code::ENTER => self.v.disp.keep(),
                keys::code::ESC => self.v.disp.revert(),
                _ => return,
            }
            return self.mark(cx);
        }
        if self.v.on(Cat::Network) && self.v.ts.key(k) {
            return self.mark(cx);
        }
        if self.v.on(Cat::Assistant) && self.v.ai.key(k) {
            return self.mark(cx);
        }
        if self.v.on(Cat::Voice) && self.v.vc.key(k) {
            return self.mark(cx);
        }
        if self.v.on(Cat::Sync) && self.v.sync.key(k) {
            return self.mark(cx);
        }
        if self.v.cat == Cat::Tools {
            if self.v.tools.key(k, &self.v.text, self.v.win) {
                return self.mark(cx);
            }
            if k.code == keys::code::ESC && !self.v.search.focused {
                return self.select(cx, Cat::Assistant);
            }
        }
        if k.ctrl && k.letter == Some('f') {
            self.v.search.focused = true;
            return self.mark(cx);
        }
        if self.v.search.focused {
            match k.code {
                keys::code::ESC => {
                    if self.v.search.is_empty() {
                        self.v.search.focused = false;
                    } else {
                        self.v.search.set("");
                        self.v.refresh_search();
                    }
                }
                keys::code::ENTER => {
                    if let Some(f) = self.v.results.first().copied() {
                        self.reveal(cx, f);
                    }
                }
                _ => {
                    if self.v.search.key(k) == FieldEvent::Changed {
                        self.v.refresh_search();
                    }
                }
            }
            return self.mark(cx);
        }
        // Typing anywhere else searches.
        if let Some(ch) = k.text().filter(|c| !c.is_control() && !c.is_whitespace() && !k.ctrl && !k.alt) {
            self.v.search.focused = true;
            self.v.search.set(&ch.to_string());
            self.v.refresh_search();
            return self.mark(cx);
        }
        if k.code == keys::code::ESC {
            if !self.v.search.is_empty() {
                self.v.search.set("");
                self.v.refresh_search();
                return self.mark(cx);
            }
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if let Some(d) = msg.strip_prefix("debug ") {
            return self.debug(cx, d);
        }
        // The voice daemon's answers to the Voice page.
        if msg.starts_with("voice ") {
            let visible = self.page_shown(Cat::Voice);
            if self.v.vc.message(msg, visible) && self.id.is_some() {
                self.mark(cx);
            }
            return;
        }
        // A download of the Voice page moved (the Assistant page asks by itself).
        if msg == lite_ai::downloads::jobs::CHANGED {
            if self.page_shown(Cat::Voice) {
                self.v.vc.downloads();
                self.mark(cx);
            }
            return;
        }
        // lite-sync's state changed.
        if msg == "sync status" {
            if self.page_shown(Cat::Sync) {
                self.v.sync.read();
                self.v.sync_switches(true);
                self.mark(cx);
            }
            return;
        }
        if let Some(rest) = msg.strip_prefix("tailscale") {
            // `tailscale [PORT[:HTTPS_PORT][/PATH]]`: the page, for that app's port.
            let target = Some(rest.trim()).filter(|t| !t.is_empty()).map(lite_tailscale::Target::parse);
            self.open(cx);
            self.select(cx, Cat::Network);
            self.v.ts.show(target);
            return;
        }
        let mut words = msg.split_whitespace();
        let verb = words.next().unwrap_or("");
        let cat = words.next().and_then(Cat::from_id);
        match verb {
            "assistant" | "voice" | "tools" => {
                self.open(cx);
                self.select(cx, Cat::from_id(verb).unwrap_or(Cat::Assistant));
            }
            // Who writes songs, on the Assistant page (Studio asks for it).
            "music" => {
                self.open(cx);
                self.go(cx, Cat::Assistant, "lite.settings.music.title", true);
            }
            // Who draws pictures (the chat asks for it).
            "images" => {
                self.open(cx);
                self.go(cx, Cat::Assistant, "settings.section.images", true);
            }
            // The desktop's menu: which wallpaper.
            "background" => {
                self.open(cx);
                self.go(cx, Cat::Appearance, "settings.appearance.background.heading", false);
            }
            "open" => {
                self.open(cx);
                if let Some(c) = cat {
                    self.select(cx, c);
                }
                // One setting of it, by its key: what the launcher found.
                if let Some(e) = words.next().and_then(|k| INDEX.iter().find(|e| e.key == k)) {
                    self.go(cx, e.cat, e.key, false);
                }
            }
            "close" => self.close(cx),
            "toggle" if self.id.is_some() => self.close(cx),
            "toggle" => {
                self.open(cx);
                if let Some(c) = cat {
                    self.select(cx, c);
                }
            }
            "reload" if self.id.is_some() => {
                // Pins changed from the dock or the launcher while open.
                let s = Settings::load();
                let same = s == self.v.settings;
                self.v.settings = s;
                // A picture's film comes a while after it.
                if self.v.read_wallpaper() || !same {
                    // The colour follows the wallpaper.
                    self.v.sync_switches(true);
                    self.mark(cx);
                }
            }
            _ => {}
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        // A key written here (or by lite-theme) slides its switch.
        self.v.sync_switches(true);
        if self.v.on(Cat::Appearance) || self.v.on(Cat::Home) {
            self.v.read_themes();
        }
        cx.mark_all();
    }

    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        GROUPS.iter().enumerate().map(|(i, g)| MenuEntry::section(i as u32, g.title(), Some(g.icon()), *g == self.v.cat.group()).at(Spot::new(Title::View))).collect()
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, n: u32) {
        if let Some(g) = GROUPS.get(n as usize) {
            self.select(cx, g.first());
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if self.page_shown(Cat::Network) {
            self.v.ts.tick(now);
        }
        if self.page_shown(Cat::Assistant) {
            self.v.ai.tick(now);
        }
        let Some(id) = self.id else {
            // Without a window nothing moves and nobody reads a toast.
            self.fx_running = false;
            for toast in [&mut self.v.ts.toast, &mut self.v.ai.toast, &mut self.v.vc.toast, &mut self.v.disp.toast, &mut self.v.sync.toast, &mut self.v.defaults.toast, &mut self.v.tools.toast] {
                toast.expire(now);
            }
            return;
        };
        if let Some(fc) = self.v.chooser.as_mut() {
            let e = fc.tick();
            self.chooser_event(cx, e);
        }
        if self.v.disp.tick(now) {
            cx.mark(id);
        }
        for toast in [&mut self.v.ts.toast, &mut self.v.ai.toast, &mut self.v.vc.toast, &mut self.v.disp.toast, &mut self.v.sync.toast, &mut self.v.defaults.toast, &mut self.v.tools.toast] {
            if toast.expire(now) {
                if let Some(r) = toast.rect {
                    // With its shadow.
                    cx.mark_area(id, lite_ui::geom::inflate(r, lite_ui::widgets::CARD_MARGIN));
                }
            }
        }
        if std::mem::take(&mut self.v.again) {
            cx.mark(id);
        }
        let running = self.v.fx.running();
        let switching = self.v.switches.iter().any(Anim::running) || self.v.ai.animating() || self.v.tools.animating();
        let scrolling = self.v.scroll.running() || self.v.list_scroll.running() || self.v.tools.scrolls();
        let found = self.v.found.is_some_and(|(_, at)| at.elapsed() < FOUND_FOR);
        if !found {
            self.v.found = None;
        }
        self.fx_running = !running.is_empty() || switching || scrolling || found;
        if self.v.tools.scrolls() {
            cx.mark(id);
            return;
        }
        self.mark_scrolled(cx, id);
        if found {
            if let Some((key, _)) = self.v.found {
                let base = self.v.body.1 - self.v.scroll.offset();
                if let Some(&(_, y, h)) = self.v.marks.iter().find(|m| m.0 == key) {
                    let r = (self.v.body.0, y + base, self.v.body.2, h);
                    if lite_ui::overlaps(r, self.v.body) {
                        cx.mark_area(id, r);
                    }
                }
            }
        }
        let moving = |h: Hit| {
            running.contains(&h) || SWITCHES.iter().enumerate().any(|(i, s)| h == Hit::Toggle(*s) && self.v.switches[i].running()) || (h == Hit::Ai(AiHit::Enabled) && self.v.ai.animating()) || matches!(h, Hit::Tools(t) if self.v.tools.moves(t))
        };
        for (r, h) in self.v.hits.iter().chain(self.v.list_hits.iter()) {
            if moving(*h) {
                cx.mark_area(id, lite_ui::geom::inflate(*r, 2.0));
            }
        }
        for (r, h) in &self.v.body_hits {
            // Marks of the scrolled page stay inside it.
            let r = lite_ui::geom::inflate(*r, 2.0);
            if moving(*h) && lite_ui::overlaps(r, self.v.body) {
                cx.mark_area(id, r);
            }
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.id == Some(id) && (self.fx_running || self.v.again || self.v.chooser.as_ref().is_some_and(FileChooser::animating))
    }

    fn wake_in(&self) -> Option<Duration> {
        let at = Instant::now();
        let poll = self.v.ts.deadline().filter(|_| self.page_shown(Cat::Network));
        let ai_poll = self.v.ai.deadline().filter(|_| self.page_shown(Cat::Assistant));
        let toasts = [self.v.ts.toast.deadline(), self.v.ai.toast.deadline(), self.v.vc.toast.deadline(), self.v.sync.toast.deadline(), self.v.defaults.toast.deadline(), self.v.tools.toast.deadline(), self.v.disp.toast.deadline(), self.v.disp.deadline().filter(|_| self.id.is_some())];
        [poll, ai_poll].into_iter().chain(toasts).flatten().min().map(|t| t.saturating_duration_since(at) + Duration::from_millis(5))
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        let mut v: Vec<_> = self.v.machine.fd().into_iter().chain(self.v.backs.as_ref().map(Backdrops::fd)).collect();
        v.extend(self.v.ts.fds());
        v.extend(self.v.ai.fds());
        v.extend(self.v.disp.fds());
        v.extend(self.v.sync.fds());
        v.extend(self.v.tools.fds());
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        // What is read off this thread and the wallpaper's picture come before the pages.
        let machine = self.v.machine.fd().is_some() as usize;
        let own = machine + self.v.backs.is_some() as usize;
        if index < own {
            if index < machine {
                if self.v.machine.take() {
                    self.v.heard();
                    self.v.sync_switches(true);
                    self.mark(cx);
                }
            } else if self.v.backs.as_mut().is_some_and(Backdrops::take) {
                self.wear(cx);
                self.mark(cx);
            }
            return;
        }
        let index = index - own;
        // The Tailscale page's descriptors first, then the Assistant page's, then the screens',
        // the Sync page's, the tools' last.
        let ts = self.v.ts.fds().len();
        let ai = self.v.ai.fds().len();
        let changed = if index < ts {
            let visible = self.page_shown(Cat::Network);
            let changed = self.v.ts.fd_ready(index, visible);
            self.v.sync_switches(true);
            changed
        } else if index >= ts + ai + self.v.disp.fds().len() {
            let at = index - ts - ai - self.v.disp.fds().len();
            match at.checked_sub(self.v.sync.fds().len()) {
                Some(at) => self.v.tools.fd_ready(at, &self.v.text, self.v.win),
                None => self.v.sync.fd_ready(at),
            }
        } else if index >= ts + ai {
            self.v.disp.fd_ready()
        } else {
            let visible = self.page_shown(Cat::Assistant);
            self.v.ai.fd_ready(index - ts, visible)
        };
        if changed {
            self.mark(cx);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A program that starts this one passes the whole message as one word.
    let arg = args.first().and_then(|a| a.split(' ').next());
    if arg == Some(lite_tailscale::daemon::FLAG) {
        std::process::exit(lite_tailscale::daemon::run());
    }
    if arg == Some(lite_ai::ollama::daemon::FLAG) {
        std::process::exit(lite_ai::ollama::daemon::run());
    }
    if arg == Some(lite_ai::downloads::jobs::FLAG) {
        std::process::exit(lite_ai::downloads::jobs::run());
    }
    if arg == Some(lite_ai::first::COMMAND) {
        lite_ai::http::enable_https();
        std::process::exit(first::run());
    }
    // The settings by name, for the launcher's search.
    if arg == Some("index") {
        i18n::load(APP, include_str!("../i18n/en.json"));
        print!("{}", nav::index());
        return;
    }
    // The command for a running copy: `open [CAT]`, `assistant`, `tailscale [TARGET]`...
    let msg = args.join(" ").trim().to_string();
    let known = matches!(arg, None | Some("open" | "close" | "toggle" | "assistant" | "music" | "images" | "voice" | "tools" | "background" | "tailscale" | "debug"));
    if !known {
        eprintln!("usage: {APP} [open|close|toggle] [{}] | assistant | tools | music | images | voice | background | index | tailscale [PORT[:HTTPS_PORT][/PATH]]", ["home"].into_iter().chain(CATS.map(|c| c.id())).collect::<Vec<_>>().join("|"));
        std::process::exit(2);
    }
    if !msg.is_empty() && bus::send(APP, &msg) {
        return;
    }
    if arg == Some("close") {
        return;
    }
    // Model lists of HTTPS endpoints (the chat does without: it uses curl).
    lite_ai::http::enable_https();
    // The shell theme keys and built-in themes, before anything draws.
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    app::run(APP, |cx: &mut Cx<SettingsApp>| {
        let mut p = SettingsApp {
            id: None,
            v: View {
                text: Text::new(),
                cat: Cat::Home,
                part: 0,
                search: TextField::default(),
                results: Vec::new(),
                hits: Vec::new(),
                top: Top::default(),
                list_hits: Vec::new(),
                list_area: (0.0, 0.0, 0.0, 0.0),
                list_scroll: Scroll::default(),
                nothing: Empty::default(),
                title: PageTitle::default(),
                titled: false,
                body_hits: Vec::new(),
                body: (0.0, 0.0, 0.0, 0.0),
                scroll: Scroll::default(),
                marks: Vec::new(),
                reveal: None,
                reveal_top: false,
                found: None,
                was_barred: false,
                again: false,
                lines: Vec::new(),
                fx: Fades::default(),
                switches: std::array::from_fn(|_| Anim::new(0.0)),
                settings: Settings::load(),
                apps: Vec::new(),
                machine: Machine::default(),
                small: Vec::new(),
                small_gen: 0,
                backs: None,
                head: Head::default(),
                host: String::new(),
                updates: 0,
                ai_on: false,
                ai_now: Default::default(),
                previews: Vec::new(),
                previews_gen: 0,
                tracks: [(0.0, 1.0); 10],
                drag: None,
                menu: None,
                rd: Readings::default(),
                win: (0.0, 0.0),
                compact: false,
                ts: tailscale::Page::default(),
                ai: assistant::Page::default(),
                vc: voice::Page::default(),
                vc_summary: String::new(),
                disp: display::Page::default(),
                input: input::Page::default(),
                sync: sync::Page::default(),
                defaults: defaults::Page::default(),
                tools: tools::Page::default(),
                chooser: None,
                kept: None,
                film: false,
                place: None,
            },
            fx_running: false,
        };
        if !msg.is_empty() {
            p.message(cx, &msg);
        }
        p
    });
}
